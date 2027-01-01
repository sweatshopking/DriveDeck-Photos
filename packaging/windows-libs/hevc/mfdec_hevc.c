/*
 * HEVC through Windows' own decoder (Media Foundation)
 *
 * SPDX-FileCopyrightText: © 2026 sweatshopking
 * SPDX-License-Identifier: LGPL-2.1-or-later
 *
 * This file is made for FFmpeg, and is free software; you can redistribute it and/or
 * modify it under the terms of the GNU Lesser General Public
 * License as published by the Free Software Foundation; either
 * version 2.1 of the License, or (at your option) any later version.
 *
 * It is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 * Lesser General Public License for more details.
 */

/*
 * Nothing in here decodes HEVC: each packet goes to the decoder that Microsoft sells in its Store, and the pictures come back. It's the
 * one way both HEIC photos (libheif asks FFmpeg for them) and videos (mpv does) are opened in DriveDeck Photos on Windows.
 *
 * What goes wrong is told apart, and is the first word of the line it's logged with. Photos goes by these words (src/engine/hevc.rs):
 *   HEVC-MISSING  Windows has no decoder for it. Nothing else is wrong.               AVERROR_DECODER_NOT_FOUND
 *   HEVC-REFUSED  Windows has one, it gave up, and this file is of a kind that Microsoft doesn't say it takes.   AVERROR_PATCHWELCOME
 *   HEVC-FAILED   It went wrong although Microsoft says it takes this kind: a damaged file, or a fault in here.  AVERROR_EXTERNAL
 * Nothing is refused beforehand: a newer decoder, or the graphics card, may take more than Microsoft says.
 */

#define COBJMACROS
#if !defined(_WIN32_WINNT) || _WIN32_WINNT < 0x0602
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0602
#endif

#include "config_components.h"

#include "mf_utils.h"
#include <combaseapi.h>
#include "compat/w32dlfcn.h"

#include "libavutil/imgutils.h"
#include "libavutil/intreadwrite.h"
#include "libavutil/mathematics.h"
#include "libavutil/mem.h"
#include "libavutil/opt.h"
#include "libavutil/refstruct.h"
#include "libavutil/thread.h"

#include "codec_internal.h"
#include "decode.h"
#include "get_bits.h"
#include "golomb.h"
#include "internal.h"
#include "hevc/hevc.h"
#include "hevc/parse.h"
#include "hevc/ps.h"
#include "hevc/sei.h"

#if CONFIG_D3D11VA
#include <d3d11.h>
#include "libavutil/hwcontext.h"
#include "libavutil/hwcontext_d3d11va.h"
#endif

// What was given to the decoder before its first picture: given once more, should the graphics card not be up to it.
#define KEPT 32
// Pictures come back in another order than they went in, with the time they went in with.
#define TIMES 64

typedef struct Time {
    int64_t at, pts, duration;
} Time;

typedef struct MFHEVCContext {
    const AVClass *class;
    HMODULE library;
    MFFunctions f;
    int started;

    IMFTransform *mft;
    // as the decoder says it gives its pictures
    DWORD out_size;
    int provides, p010, stride, rows, width;

    int use_card;
#if CONFIG_D3D11VA
    AVBufferRef *card;
    IMFDXGIDeviceManager *manager;
#endif

    HEVCParamSets ps;
    HEVCSEI sei;
    H2645SEI light;         ///< of what's said beside the pictures, only how bright they were made: it holds for all that follow
    const HEVCSPS *sps;     ///< of the pictures that come out now
    const HEVCSPS *next;    ///< of those that go in now

    AVPacket *pkt;
    int waiting;            ///< pkt still has to go in
    AVPacket *kept[KEPT];
    int nb_kept, again;     ///< how many are kept, and how many of them have gone in
    int lost;               ///< packets that nothing could be made of, as nothing said what kind they are
    int in, out;            ///< packets and pictures since the start or the last flush
    int ended;              ///< there's nothing more to come
    int draining;
    int failed;             ///< the last call ended with an error
    int shown;              ///< there was a picture at any time

    Time times[TIMES];
    unsigned nb_times;
} MFHEVCContext;

#define LOAD(name) do { \
        c->f.name = (void *)GetProcAddress(c->library, #name); \
        if (!c->f.name) \
            return AVERROR_DECODER_NOT_FOUND; \
    } while (0)

static int load(MFHEVCContext *c)
{
    // (Windows N comes without it)
    c->library = dlopen("mfplat.dll", 0);
    if (!c->library)
        return AVERROR_DECODER_NOT_FOUND;
    LOAD(MFStartup);
    LOAD(MFShutdown);
    LOAD(MFCreateAlignedMemoryBuffer);
    LOAD(MFCreateSample);
    LOAD(MFCreateMediaType);
    LOAD(MFTEnumEx);
#if CONFIG_D3D11VA
    LOAD(MFCreateDXGIDeviceManager);
#endif
    return 0;
}

// As many as Windows has, the best first; to be freed with let_go. 0: none.
static UINT32 find(MFHEVCContext *c, IMFActivate ***all)
{
    MFT_REGISTER_TYPE_INFO in = { MFMediaType_Video, ff_MFVideoFormat_HEVC };
    UINT32 n = 0;

    *all = NULL;
    if (FAILED(c->f.MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                              &in, NULL, all, &n)))
        return 0;
    return n;
}

static void let_go(IMFActivate **all, UINT32 n)
{
    for (UINT32 i = 0; i < n; i++)
        IMFActivate_Release(all[i]);
    CoTaskMemFree(all);
}

static int missing(AVCodecContext *avctx)
{
    av_log(avctx, AV_LOG_ERROR, "HEVC-MISSING: Windows has no decoder for HEVC\n");
    return AVERROR_DECODER_NOT_FOUND;
}

// Is it of a kind that Microsoft says its decoder takes? (learn.microsoft.com, "H.265 / HEVC Video Decoder": Main, Main Still Picture,
// and Main 10, which are 4:2:0 with 8 or 10 bits, from 48 x 48 to 4096 x 2304.)
static int as_documented(const HEVCSPS *sps)
{
    return sps->chroma_format_idc == 1 && sps->bit_depth == sps->bit_depth_chroma &&
           (sps->bit_depth == 8 || sps->bit_depth == 10) &&
           sps->width >= 48 && sps->height >= 48 && sps->width <= 4096 && sps->height <= 2304;
}

static int went_wrong(AVCodecContext *avctx, const char *what, HRESULT hr)
{
    MFHEVCContext *c = avctx->priv_data;
    const HEVCSPS *sps = c->next ? c->next : c->sps;
    static const char *const chroma[] = { "4:0:0", "4:2:0", "4:2:2", "4:4:4" };
    // (out of memory is out of memory, whatever the kind)
    int refused = sps && !as_documented(sps) && hr != E_OUTOFMEMORY && !c->shown;
    // (with the graphics card it's tried again without, and only that counts)
    int level = c->use_card ? AV_LOG_VERBOSE : AV_LOG_ERROR;

    if (!sps) {
        av_log(avctx, level, "HEVC-FAILED: %s: %s, and nothing says what kind it is\n", what, ff_hr_str(hr));
        return AVERROR_INVALIDDATA;
    }
    av_log(avctx, level, "%s: %s: %s (%s, %d bits, %dx%d)\n", refused ? "HEVC-REFUSED" : "HEVC-FAILED", what,
           ff_hr_str(hr), chroma[sps->chroma_format_idc & 3], sps->bit_depth, sps->width, sps->height);
    return refused ? AVERROR_PATCHWELCOME : AVERROR_EXTERNAL;
}

// What the file says of its pictures, as FFmpeg's own decoder passes it on.
static int adopt(AVCodecContext *avctx)
{
    MFHEVCContext *c = avctx->priv_data;
    const HEVCSPS *sps = c->next;
    const H2645VUI *vui;
    const HEVCWindow *w;
    int ret, num = 0, den = 0;

    if (!sps)
        return 0;
    av_refstruct_replace(&c->sps, sps);
    vui = &sps->vui.common;
    w   = &sps->output_window;

    ret = ff_set_dimensions(avctx, sps->width, sps->height);
    if (ret < 0)
        return ret;
    avctx->pix_fmt      = sps->pix_fmt;
    avctx->width        = sps->width  - w->left_offset - w->right_offset;
    avctx->height       = sps->height - w->top_offset  - w->bottom_offset;
    avctx->has_b_frames = sps->temporal_layer[sps->max_sub_layers - 1].num_reorder_pics;
    avctx->profile      = sps->ptl.general_ptl.profile_idc;
    avctx->level        = sps->ptl.general_ptl.level_idc;
    ff_set_sar(avctx, vui->sar);

    avctx->color_range = vui->video_signal_type_present_flag && vui->video_full_range_flag ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
    avctx->color_primaries = vui->colour_description_present_flag ? vui->colour_primaries         : AVCOL_PRI_UNSPECIFIED;
    avctx->color_trc       = vui->colour_description_present_flag ? vui->transfer_characteristics : AVCOL_TRC_UNSPECIFIED;
    avctx->colorspace      = vui->colour_description_present_flag ? vui->matrix_coeffs            : AVCOL_SPC_UNSPECIFIED;
    if (c->sei.common.alternative_transfer.present) {
        int trc = c->sei.common.alternative_transfer.preferred_transfer_characteristics;
        if (av_color_transfer_name(trc) && trc != AVCOL_TRC_UNSPECIFIED)
            avctx->color_trc = trc;
    }
    avctx->chroma_sample_location = AVCHROMA_LOC_UNSPECIFIED;
    if (sps->chroma_format_idc == 1) {
        if (!vui->chroma_loc_info_present_flag)
            avctx->chroma_sample_location = AVCHROMA_LOC_LEFT;
        else if (vui->chroma_sample_loc_type_top_field <= 5)
            avctx->chroma_sample_location = vui->chroma_sample_loc_type_top_field + 1;
    }

    if (sps->vps && sps->vps->vps_timing_info_present_flag) {
        num = sps->vps->vps_num_units_in_tick;
        den = sps->vps->vps_time_scale;
    } else if (sps->vui.vui_timing_info_present_flag) {
        num = sps->vui.vui_num_units_in_tick;
        den = sps->vui.vui_time_scale;
    }
    if (num > 0 && den > 0)
        av_reduce(&avctx->framerate.den, &avctx->framerate.num, num, den, 1 << 30);
    return 0;
}

// Of what was just read, what's used later.
static void keep_light(MFHEVCContext *c)
{
    const H2645SEI *now = &c->sei.common;

    if (now->mastering_display.present)
        c->light.mastering_display = now->mastering_display;
    if (now->content_light.present)
        c->light.content_light = now->content_light;
    if (now->ambient_viewing_environment.present)
        c->light.ambient_viewing_environment = now->ambient_viewing_environment;
    ff_hevc_reset_sei(&c->sei);
}

// Reads what comes before a packet's picture, and which of it the picture goes by.
static void look_at(AVCodecContext *avctx, const AVPacket *pkt)
{
    MFHEVCContext *c = avctx->priv_data;
    const uint8_t *p = pkt->data, *end = p + pkt->size;
    int nalff, length = 0;

    for (; end - p > 6; p++) {
        int type;
        if (p[0] || p[1] || p[2] != 1)
            continue;
        type = p[3] >> 1 & 0x3f;
        if (type >= HEVC_NAL_VPS)
            continue;
        if (p > pkt->data) {
            ff_hevc_decode_extradata(pkt->data, p - pkt->data, &c->ps, &c->sei, &nalff, &length, 0, 0, avctx);
            keep_light(c);
        }
        // (only where one begins that needs none before it can another kind begin, too)
        if (type >= HEVC_NAL_BLA_W_LP && type <= HEVC_NAL_RSV_IRAP_VCL23 && !(p[3] & 1) && !(p[4] >> 3)) {
            GetBitContext gb;
            if (init_get_bits8(&gb, p + 5, FFMIN(end - p - 5, 8)) >= 0 && get_bits1(&gb)) {
                unsigned pps;
                skip_bits1(&gb);
                pps = get_ue_golomb(&gb);
                if (pps < HEVC_MAX_PPS_COUNT && c->ps.pps_list[pps])
                    av_refstruct_replace(&c->next, c->ps.pps_list[pps]->sps);
            }
        }
        return;
    }
}

static void close_mft(AVCodecContext *avctx)
{
    MFHEVCContext *c = avctx->priv_data;

    if (c->mft)
        IMFTransform_Release(c->mft);
    c->mft = NULL;
#if CONFIG_D3D11VA
    if (c->manager)
        IMFDXGIDeviceManager_Release(c->manager);
    c->manager = NULL;
    av_buffer_unref(&c->card);
#endif
}

// Lets it use the graphics card. It's no matter if that can't be: then it uses the processor.
static void with_card(AVCodecContext *avctx)
{
#if CONFIG_D3D11VA
    MFHEVCContext *c = avctx->priv_data;
    IMFAttributes *a = NULL;
    UINT32 can = 0;
    UINT token;
    AVD3D11VADeviceContext *d;

    if (!c->use_card)
        return;
    c->use_card = 0;
    if (SUCCEEDED(IMFTransform_GetAttributes(c->mft, &a)) && a) {
        IMFAttributes_GetUINT32(a, &ff_MF_SA_D3D11_AWARE, &can);
        IMFAttributes_Release(a);
    }
    if (!can || av_hwdevice_ctx_create(&c->card, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0) < 0)
        return;
    d = ((AVHWDeviceContext *)c->card->data)->hwctx;
    c->use_card = SUCCEEDED(c->f.MFCreateDXGIDeviceManager(&token, &c->manager)) &&
                  SUCCEEDED(IMFDXGIDeviceManager_ResetDevice(c->manager, (IUnknown *)d->device, token)) &&
                  SUCCEEDED(IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_SET_D3D_MANAGER, (ULONG_PTR)c->manager));
    if (!c->use_card)
        IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_SET_D3D_MANAGER, 0);
    av_log(avctx, AV_LOG_VERBOSE, "on the %s\n", c->use_card ? "graphics card" : "processor");
#endif
}

// Settles how the pictures come out: with 10 bits where they have that, else 8.
static HRESULT choose_output(AVCodecContext *avctx)
{
    MFHEVCContext *c = avctx->priv_data;
    const HEVCSPS *sps = c->next ? c->next : c->sps;
    const GUID *want = sps && sps->bit_depth > 8 ? &MFVideoFormat_P010 : &MFVideoFormat_NV12;
    MFT_OUTPUT_STREAM_INFO info = { 0 };
    IMFMediaType *best = NULL, *t;
    HRESULT hr;
    UINT32 v, w, h;

    for (int i = 0; SUCCEEDED(IMFTransform_GetOutputAvailableType(c->mft, 0, i, &t)); i++) {
        GUID sub;
        if (SUCCEEDED(IMFMediaType_GetGUID(t, &MF_MT_SUBTYPE, &sub)) &&
            (IsEqualGUID(&sub, want) || !best && (IsEqualGUID(&sub, &MFVideoFormat_NV12) || IsEqualGUID(&sub, &MFVideoFormat_P010)))) {
            if (best)
                IMFMediaType_Release(best);
            best    = t;
            c->p010 = IsEqualGUID(&sub, &MFVideoFormat_P010);
            if (IsEqualGUID(&sub, want))
                break;
        } else
            IMFMediaType_Release(t);
    }
    if (!best)
        return MF_E_INVALIDMEDIATYPE;
    hr = IMFTransform_SetOutputType(c->mft, 0, best, 0);
    if (SUCCEEDED(hr))
        hr = ff_MFGetAttributeSize((IMFAttributes *)best, &MF_MT_FRAME_SIZE, &w, &h);
    if (SUCCEEDED(hr)) {
        c->width  = w;
        c->rows   = h;
        c->stride = SUCCEEDED(IMFMediaType_GetUINT32(best, &MF_MT_DEFAULT_STRIDE, &v)) ? (INT32)v : w << c->p010;
        hr = IMFTransform_GetOutputStreamInfo(c->mft, 0, &info);
        c->out_size = info.cbSize;
        c->provides = !!(info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES));
    }
    IMFMediaType_Release(best);
    return hr;
}

static int open_mft(AVCodecContext *avctx)
{
    MFHEVCContext *c = avctx->priv_data;
    const HEVCSPS *sps = c->next;
    IMFActivate **all;
    IMFMediaType *t = NULL;
    UINT32 n = find(c, &all);
    HRESULT hr = E_FAIL;

    if (!n)
        return missing(avctx);
    for (UINT32 i = 0; i < n && !c->mft; i++)
        hr = IMFActivate_ActivateObject(all[i], &IID_IMFTransform, (void **)&c->mft);
    let_go(all, n);
    if (!c->mft)
        return went_wrong(avctx, "starting Windows' decoder", hr);
    with_card(avctx);

    hr = c->f.MFCreateMediaType(&t);
    if (FAILED(hr))
        return went_wrong(avctx, "describing it", hr);
    IMFMediaType_SetGUID(t, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    IMFMediaType_SetGUID(t, &MF_MT_SUBTYPE, &ff_MFVideoFormat_HEVC);
    IMFMediaType_SetUINT32(t, &MF_MT_INTERLACE_MODE, MFVideoInterlace_MixedInterlaceOrProgressive);
    ff_MFSetAttributeSize((IMFAttributes *)t, &MF_MT_FRAME_SIZE, sps->width, sps->height);
    ff_MFSetAttributeRatio((IMFAttributes *)t, &MF_MT_PIXEL_ASPECT_RATIO, 1, 1);
    // (Microsoft's decoder wants to be told of 10 bits: the same page. Other kinds aren't made out to be one that it takes.)
    if (as_documented(sps))
        IMFMediaType_SetUINT32(t, &MF_MT_MPEG2_PROFILE, sps->bit_depth > 8 ? 2 : 1);
    hr = IMFTransform_SetInputType(c->mft, 0, t, 0);
    IMFMediaType_Release(t);
    if (FAILED(hr))
        return went_wrong(avctx, "telling Windows' decoder what comes", hr);
    hr = choose_output(avctx);
    if (FAILED(hr))
        return went_wrong(avctx, "settling how the pictures come", hr);
    IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
    IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    return 0;
}

static void drop_kept(MFHEVCContext *c)
{
    for (int i = 0; i < c->nb_kept; i++)
        av_packet_free(&c->kept[i]);
    c->nb_kept = c->again = 0;
}

static AVRational base(const AVCodecContext *avctx)
{
    AVRational tb = avctx->pkt_timebase;
    return tb.num > 0 && tb.den > 0 ? tb : (AVRational){ 1, 10000000 };
}

static int give(AVCodecContext *avctx, const AVPacket *pkt)
{
    MFHEVCContext *c = avctx->priv_data;
    IMFSample *s;
    HRESULT hr;

    look_at(avctx, pkt);
    // (in the middle of things, after looking for a place in a video: nothing can be made of it yet)
    if (!c->next) {
        c->lost++;
        return 0;
    }
    if (!c->mft) {
        int ret = open_mft(avctx);
        if (ret < 0)
            return ret;
    }
    s = ff_create_memory_sample(&c->f, pkt->data, pkt->size, 0);
    if (!s)
        return AVERROR(ENOMEM);
    if (pkt->pts != AV_NOPTS_VALUE) {
        int64_t at = av_rescale_q(pkt->pts, base(avctx), (AVRational){ 1, 10000000 });
        c->times[c->nb_times++ % TIMES] = (Time){ at, pkt->pts, pkt->duration };
        IMFSample_SetSampleTime(s, at);
        if (pkt->duration > 0)
            IMFSample_SetSampleDuration(s, av_rescale_q(pkt->duration, base(avctx), (AVRational){ 1, 10000000 }));
    }
    if (pkt->flags & AV_PKT_FLAG_KEY)
        IMFSample_SetUINT32(s, &MFSampleExtension_CleanPoint, TRUE);
    hr = IMFTransform_ProcessInput(c->mft, 0, s, 0);
    IMFSample_Release(s);
    if (hr == MF_E_NOTACCEPTING)
        return AVERROR(EAGAIN);
    if (FAILED(hr))
        return went_wrong(avctx, "giving it to Windows' decoder", hr);
    c->in++;
    return 0;
}

// Each colour on its own, as FFmpeg's decoder gives them, without what's only there to fill up the last blocks (if that's still there:
// `whole`). It comes with 8 or 16 bits for each number, and with a quarter of the colours; the picture has as many as the file says.
static void copy(const MFHEVCContext *c, AVFrame *frame, const uint8_t *y, ptrdiff_t stride, int rows, int whole)
{
    const HEVCSPS *sps = c->sps;
    const int left = whole ? sps->output_window.left_offset : 0, top = whole ? sps->output_window.top_offset : 0;
    const int deep = sps->bit_depth > 8, down = 16 - sps->bit_depth, up = sps->bit_depth - 8;
    const int sx = sps->hshift[1], sy = sps->vshift[1];
    const uint8_t *uv = y + stride * rows;

// one number of a row, in the bits of the picture
#define NUMBER(row, x) (c->p010 ? ((const uint16_t *)(row))[x] >> down : (row)[x] << up)
#define ROW(to, n, row, at) do { \
        if (deep) \
            for (int x = 0; x < (n); x++) ((uint16_t *)(to))[x] = NUMBER(row, at); \
        else if (c->p010) \
            for (int x = 0; x < (n); x++) (to)[x] = ((const uint16_t *)(row))[at] >> 8; \
        else \
            for (int x = 0; x < (n); x++) (to)[x] = (row)[at]; \
    } while (0)

    for (int i = 0; i < frame->height; i++)
        ROW(frame->data[0] + i * frame->linesize[0], frame->width, y + stride * (top + i), left + x);
    if (!sps->chroma_format_idc)
        return;
    for (int i = 0; i < AV_CEIL_RSHIFT(frame->height, sy); i++) {
        const uint8_t *row = uv + stride * ((top + (i << sy)) >> 1);
        const int n = AV_CEIL_RSHIFT(frame->width, sx);
        for (int k = 0; k < 2; k++)
            ROW(frame->data[1 + k] + i * frame->linesize[1 + k], n, row, ((left + (x << sx)) >> 1) * 2 + k);
    }
#undef ROW
#undef NUMBER
}

static int picture(AVCodecContext *avctx, IMFSample *s, AVFrame *frame)
{
    MFHEVCContext *c = avctx->priv_data;
    IMFMediaBuffer *b = NULL;
    IMF2DBuffer *flat = NULL;
    BYTE *data = NULL;
    LONG pitch = c->stride;
    LONGLONG at;
    DWORD length = 0;
    int ret, whole, rows = c->rows;
    HRESULT hr = IMFSample_ConvertToContiguousBuffer(s, &b);

    if (FAILED(hr))
        return went_wrong(avctx, "taking a picture", hr);
    // (one on the graphics card is brought over by this, too)
    if (SUCCEEDED(IMFMediaBuffer_QueryInterface(b, &IID_IMF2DBuffer, (void **)&flat))) {
#if CONFIG_D3D11VA
        IMFDXGIBuffer *on_card = NULL;
        ID3D11Texture2D *texture = NULL;
        if (SUCCEEDED(IMFMediaBuffer_QueryInterface(b, &IID_IMFDXGIBuffer, (void **)&on_card))) {
            if (SUCCEEDED(IMFDXGIBuffer_GetResource(on_card, &IID_ID3D11Texture2D, (void **)&texture))) {
                D3D11_TEXTURE2D_DESC d;
                ID3D11Texture2D_GetDesc(texture, &d);
                rows = d.Height;
                ID3D11Texture2D_Release(texture);
            }
            IMFDXGIBuffer_Release(on_card);
        }
#endif
        hr = IMF2DBuffer_Lock2D(flat, &data, &pitch);
    } else
        hr = IMFMediaBuffer_Lock(b, &data, NULL, &length);
    if (FAILED(hr)) {
        ret = went_wrong(avctx, "reading a picture", hr);
        goto end;
    }

    // (never read past what there is, whatever the decoder says of itself)
    ret = AVERROR_EXTERNAL;
    // (it may have cut off itself what's only there to fill up the last blocks)
    whole = c->width >= c->sps->width && rows >= c->sps->height;
    if (!whole && (c->width < avctx->width || rows < avctx->height) ||
        pitch < (int64_t)(whole ? c->sps->width : avctx->width) << c->p010 || !flat && length < (int64_t)pitch * rows * 3 / 2) {
        av_log(avctx, AV_LOG_ERROR, "HEVC-FAILED: a picture of %dx%d, %d a row, %s, %u bytes, for one of %dx%d, %d bits\n", c->width, rows,
               (int)pitch, c->p010 ? "P010" : "NV12", (unsigned)length, c->sps->width, c->sps->height, c->sps->bit_depth);
        goto unlock;
    }
    ret = ff_get_buffer(avctx, frame, 0);
    if (ret < 0)
        goto unlock;
    copy(c, frame, data, pitch, rows, whole);

    // (when it's to be seen: as it was said of the packet it came from)
    frame->pts     = AV_NOPTS_VALUE;
    frame->pkt_dts = AV_NOPTS_VALUE;
    frame->duration = 0;
    if (SUCCEEDED(IMFSample_GetSampleTime(s, &at))) {
        for (int i = 0; i < FFMIN(c->nb_times, TIMES); i++) {
            const Time *t = &c->times[(c->nb_times - 1 - i) % TIMES];
            if (t->at == at) {
                frame->pts      = t->pts;
                frame->duration = t->duration;
                break;
            }
        }
    }
    // (what's said anew for each picture isn't passed on: HDR10+, and Dolby Vision's own)
    ret = ff_h2645_sei_to_frame(frame, &c->light, AV_CODEC_ID_HEVC, avctx, &c->sps->vui.common,
                                c->sps->bit_depth, c->sps->bit_depth_chroma, 0);

unlock:
    if (flat)
        IMF2DBuffer_Unlock2D(flat);
    else
        IMFMediaBuffer_Unlock(b);
end:
    if (flat)
        IMF2DBuffer_Release(flat);
    IMFMediaBuffer_Release(b);
    if (ret < 0)
        av_frame_unref(frame);
    return ret;
}

static int take(AVCodecContext *avctx, AVFrame *frame)
{
    MFHEVCContext *c = avctx->priv_data;

    // (a few changes of its mind, and never for ever)
    for (int tries = 0; tries < 8; tries++) {
        MFT_OUTPUT_DATA_BUFFER o = { 0 };
        DWORD status = 0;
        HRESULT hr;
        int ret;

        if (!c->provides) {
            o.pSample = ff_create_memory_sample(&c->f, NULL, c->out_size, 0);
            if (!o.pSample)
                return AVERROR(ENOMEM);
        }
        hr = IMFTransform_ProcessOutput(c->mft, 0, 1, &o, &status);
        if (o.pEvents)
            IMFCollection_Release(o.pEvents);
        if (SUCCEEDED(hr) && o.pSample && !(o.dwStatus & MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE)) {
            ret = c->out || !c->next ? 0 : adopt(avctx);
            if (ret >= 0)
                ret = picture(avctx, o.pSample, frame);
            IMFSample_Release(o.pSample);
            return ret;
        }
        if (o.pSample)
            IMFSample_Release(o.pSample);
        if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT)
            return AVERROR(EAGAIN);
        if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
            hr = choose_output(avctx);
            if (FAILED(hr))
                return went_wrong(avctx, "settling how the pictures come", hr);
            ret = adopt(avctx);
            if (ret < 0)
                return ret;
            continue;
        }
        if (FAILED(hr))
            return went_wrong(avctx, "decoding", hr);
    }
    return went_wrong(avctx, "decoding, which never ends", E_UNEXPECTED);
}

static int step(AVCodecContext *avctx, AVFrame *frame)
{
    MFHEVCContext *c = avctx->priv_data;

    for (;;) {
        const AVPacket *pkt;
        int ret, stuck = 0, after = c->failed;

        // (after something went wrong it's the next packet's turn, or the end: the same isn't asked for over and over)
        c->failed = 0;
        if (c->mft && !after) {
            ret = take(avctx, frame);
            if (ret != AVERROR(EAGAIN))
                return ret;
            stuck = 1;
        }
        if (c->draining) {
            // (it took everything, and said nothing)
            if ((c->in || c->lost) && !c->shown && !after)
                return went_wrong(avctx, "decoding, without a picture", S_OK);
            return AVERROR_EOF;
        }
        if (c->again < c->nb_kept)
            pkt = c->kept[c->again];
        else {
            if (!c->waiting) {
                av_packet_unref(c->pkt);
                ret = c->ended ? AVERROR_EOF : ff_decode_get_packet(avctx, c->pkt);
                if (ret == AVERROR_EOF) {
                    c->ended    = 1;
                    c->draining = 1;
                    if (c->mft) {
                        IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                        IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_COMMAND_DRAIN, 0);
                    }
                    continue;
                }
                if (ret < 0)
                    return ret;
                c->waiting = 1;
            }
            pkt = c->pkt;
        }
        ret = give(avctx, pkt);
        if (ret == AVERROR(EAGAIN)) {
            if (after)
                IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_COMMAND_FLUSH, 0);
            else if (stuck)
                return went_wrong(avctx, "decoding, which neither takes nor gives", E_UNEXPECTED);
            continue;
        }
        if (pkt != c->pkt) {
            c->again++;
        } else {
            c->waiting = 0;
            if (c->use_card && !c->shown && c->nb_kept < KEPT && c->again == c->nb_kept) {
                if (!(c->kept[c->nb_kept] = av_packet_clone(pkt)))
                    return AVERROR(ENOMEM);
                c->again = ++c->nb_kept;
            }
        }
        if (ret < 0)
            return ret;
    }
}

static int mfhevc_receive(AVCodecContext *avctx, AVFrame *frame)
{
    MFHEVCContext *c = avctx->priv_data;
    int ret = step(avctx, frame);

    if (ret >= 0) {
        c->out++;
        c->shown = 1;
        drop_kept(c);
    } else if (c->use_card && ret != AVERROR(EAGAIN) && ret != AVERROR_EOF) {
        // (with the processor from now on; from the start, as long as nothing was seen)
        av_log(avctx, AV_LOG_WARNING, "the graphics card wasn't up to it: going on without it\n");
        close_mft(avctx);
        c->use_card = c->in = c->draining = c->again = 0;
        if (!c->shown)
            return mfhevc_receive(avctx, frame);
    }
    c->failed = ret < 0 && ret != AVERROR(EAGAIN) && ret != AVERROR_EOF;
    return ret;
}

static void mfhevc_flush(AVCodecContext *avctx)
{
    MFHEVCContext *c = avctx->priv_data;

    if (c->mft) {
        IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_COMMAND_FLUSH, 0);
        if (c->draining)
            IMFTransform_ProcessMessage(c->mft, MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    }
    av_packet_unref(c->pkt);
    drop_kept(c);
    c->waiting = c->ended = c->draining = c->failed = c->lost = c->in = c->out = c->nb_times = 0;
}

static av_cold int mfhevc_close(AVCodecContext *avctx)
{
    MFHEVCContext *c = avctx->priv_data;

    close_mft(avctx);
    drop_kept(c);
    av_packet_free(&c->pkt);
    av_refstruct_unref(&c->sps);
    av_refstruct_unref(&c->next);
    ff_hevc_ps_uninit(&c->ps);
    ff_hevc_reset_sei(&c->sei);
    if (c->started)
        c->f.MFShutdown();
    if (c->library)
        dlclose(c->library);
    return 0;
}

static void for_all_threads(void)
{
    CO_MTA_USAGE_COOKIE cookie;
    CoIncrementMTAUsage(&cookie);
}

static av_cold int mfhevc_init(AVCodecContext *avctx)
{
    // (any thread may use it from then on, without having to say so first: what's opened in one is closed in another)
    static AVOnce once = AV_ONCE_INIT;
    MFHEVCContext *c = avctx->priv_data;
    IMFActivate **all;
    UINT32 n;
    int ret;

    ff_thread_once(&once, for_all_threads);
    c->pkt = av_packet_alloc();
    if (!c->pkt)
        return AVERROR(ENOMEM);
    ret = load(c);
    if (ret < 0)
        return missing(avctx);
    c->started = SUCCEEDED(c->f.MFStartup(MF_VERSION, MFSTARTUP_LITE));
    if (!c->started)
        return missing(avctx);
    n = find(c, &all);
    let_go(all, n);
    if (!n)
        return missing(avctx);

    if (avctx->extradata_size > 0) {
        int nalff, length = 0;
        ff_hevc_decode_extradata(avctx->extradata, avctx->extradata_size, &c->ps, &c->sei, &nalff, &length, 0, 0, avctx);
        keep_light(c);
        for (int i = 0; i < HEVC_MAX_SPS_COUNT; i++) {
            if (c->ps.sps_list[i]) {
                av_refstruct_replace(&c->next, c->ps.sps_list[i]);
                ret = adopt(avctx);
                av_refstruct_unref(&c->next);
                return ret;
            }
        }
    }
    return 0;
}

#define OFFSET(x) offsetof(MFHEVCContext, x)
static const AVOption options[] = {
    { "card", "use the graphics card where it can", OFFSET(use_card), AV_OPT_TYPE_BOOL, { .i64 = CONFIG_D3D11VA }, 0, 1,
      AV_OPT_FLAG_VIDEO_PARAM | AV_OPT_FLAG_DECODING_PARAM },
    { NULL }
};

static const AVClass mfhevc_class = {
    .class_name = "hevc_mf",
    .item_name  = av_default_item_name,
    .option     = options,
    .version    = LIBAVUTIL_VERSION_INT,
};

const FFCodec ff_hevc_mf_decoder = {
    .p.name         = "hevc_mf",
    CODEC_LONG_NAME("HEVC through Windows' own decoder (Media Foundation)"),
    .p.type         = AVMEDIA_TYPE_VIDEO,
    .p.id           = AV_CODEC_ID_HEVC,
    .p.capabilities = AV_CODEC_CAP_DELAY | AV_CODEC_CAP_DR1,
    .p.priv_class   = &mfhevc_class,
    .priv_data_size = sizeof(MFHEVCContext),
    .init           = mfhevc_init,
    .close          = mfhevc_close,
    FF_CODEC_RECEIVE_FRAME_CB(mfhevc_receive),
    .flush          = mfhevc_flush,
    .bsfs           = "hevc_mp4toannexb",
    .caps_internal  = FF_CODEC_CAP_INIT_CLEANUP,
};
