// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Is it a receipt? Told by the words that were read in a photo (engine/reading.rs) and where they
//! are: a total with an amount beside it, and what else only a receipt says: tax, how it was paid,
//! a column of prices, a date. In the languages people shop in, and with no model of its own.

use crate::engine::reading::Line;

/// Raised when it's told in another way: what was read is kept, so that's soon done again.
pub const VERSION: u32 = 1;

/// Enough of it is there. (A menu has prices, and a ticket a date, but no total with tax and change.)
const ENOUGH: u32 = 6;

/// As `places::plain` writes them: small letters, no accents, a space for a hyphen or comma. One
/// that's longer than a word is found as it stands, in Chinese, Japanese, and Korean anywhere.
const TOTAL: &[&str] = &[
    "total",
    "totals",
    "amount due",
    "balance due",
    "amount payable",
    "grand total",
    "total due",
    "summe",
    "gesamt",
    "gesamtbetrag",
    "zu zahlen",
    "gesamtsumme",
    "endbetrag",
    "montant",
    "a payer",
    "net a payer",
    "total ttc",
    "montant du",
    "importe",
    "total a pagar",
    "totale",
    "importo",
    "da pagare",
    "totale complessivo",
    "importo pagato",
    "totaal",
    "te betalen",
    "totaalbedrag",
    "valor total",
    "valor a pagar",
    "total geral",
    "summa",
    "totalt",
    "att betala",
    "at betale",
    "i alt",
    "a betale",
    "yhteensa",
    "maksettava",
    "suma",
    "razem",
    "do zaplaty",
    "suma pln",
    "celkem",
    "k uhrade",
    "k platbe",
    "spolu",
    "na uhradu",
    "osszesen",
    "fizetendo",
    "vegosszeg",
    "de plata",
    "total lei",
    "toplam",
    "genel toplam",
    "tutar",
    "odenecek",
    "ukupno",
    "skupaj",
    "za platiti",
    "za placilo",
    "za uplatu",
    "kokku",
    "tasuda",
    "kopa",
    "apmaksai",
    "is viso",
    "moketi",
    "jumlah",
    "total bayar",
    "total belanja",
    "jumlah bayar",
    "tong cong",
    "thanh toan",
    "tong tien",
    "итог",
    "итого",
    "всего",
    "к оплате",
    "сумма",
    "сума",
    "разом",
    "до сплати",
    "усього",
    "общо",
    "всичко",
    "укупно",
    "за плащане",
    "συνολο",
    "σύνολο",
    "πληρωτεο",
    "πληρωτέο",
    "合計",
    "お会計",
    "お買上計",
    "ご請求額",
    "領収金額",
    "合计",
    "总计",
    "總計",
    "总额",
    "總額",
    "实付",
    "實付",
    "应付",
    "應付",
    "합계",
    "총액",
    "결제금액",
    "받을금액",
    "총금액",
    "결제대상금액",
];
const TAX: &[&str] = &[
    "tax",
    "vat",
    "gst",
    "hst",
    "pst",
    "qst",
    "abn",
    "sales tax",
    "tax invoice",
    "mwst",
    "ust",
    "umsatzsteuer",
    "steuer",
    "steuernummer",
    "tva",
    "ht",
    "ttc",
    "siret",
    "iva",
    "nif",
    "cif",
    "p.iva",
    "partita iva",
    "btw",
    "moms",
    "mva",
    "alv",
    "org.nr",
    "orgnr",
    "cvr",
    "ptu",
    "nip",
    "vat ptu",
    "dph",
    "dic",
    "ico",
    "afa",
    "adoszam",
    "tva a",
    "kdv",
    "vkn",
    "vergi",
    "pdv",
    "ddv",
    "oib",
    "km",
    "kmkr",
    "pvn",
    "pvm",
    "ppn",
    "npwp",
    "sst",
    "mst",
    "cnpj",
    "icms",
    "rfc",
    "ндс",
    "инн",
    "пдв",
    "іпн",
    "ддс",
    "еик",
    "фпа",
    "φπα",
    "αφμ",
    "消費税",
    "税込",
    "税抜",
    "内税",
    "外税",
    "税額",
    "税额",
    "税号",
    "稅",
    "부가세",
    "사업자",
    "과세",
];
const PAID: &[&str] = &[
    "cash",
    "change",
    "change due",
    "tendered",
    "eftpos",
    "visa",
    "mastercard",
    "maestro",
    "amex",
    "debit",
    "credit card",
    "contactless",
    "card payment",
    "approved",
    "paid",
    "cashier",
    "auth code",
    "bar",
    "gegeben",
    "ruckgeld",
    "zuruck",
    "girocard",
    "kartenzahlung",
    "ec karte",
    "kreditkarte",
    "bargeld",
    "especes",
    "rendu",
    "carte bancaire",
    "cb",
    "a rendre",
    "rendu monnaie",
    "efectivo",
    "cambio",
    "tarjeta",
    "entregado",
    "contanti",
    "contante",
    "resto",
    "bancomat",
    "pagamento elettronico",
    "carta di credito",
    "contant",
    "wisselgeld",
    "pinnen",
    "pin",
    "bankpas",
    "troco",
    "dinheiro",
    "cartao",
    "multibanco",
    "pix",
    "kontant",
    "kort",
    "bankkort",
    "vaxel",
    "tilbage",
    "dankort",
    "kateinen",
    "korttimaksu",
    "vaihtoraha",
    "pankkikortti",
    "gotowka",
    "reszta",
    "karta",
    "karta platnicza",
    "hotove",
    "hotovost",
    "vraceno",
    "platba kartou",
    "vydavok",
    "keszpenz",
    "visszajaro",
    "bankkartya",
    "numerar",
    "rest",
    "nakit",
    "para ustu",
    "kredi karti",
    "banka karti",
    "gotovina",
    "povrat",
    "kartica",
    "sularaha",
    "skaidra nauda",
    "grynieji",
    "tunai",
    "kembali",
    "kembalian",
    "baki",
    "tien mat",
    "tien thua",
    "наличными",
    "наличные",
    "сдача",
    "картой",
    "безналичными",
    "карта",
    "получено",
    "готівка",
    "картка",
    "решта",
    "в брой",
    "ресто",
    "готовина",
    "повраћај",
    "μετρητα",
    "μετρητά",
    "ρεστα",
    "ρέστα",
    "καρτα",
    "κάρτα",
    "お釣り",
    "おつり",
    "お預り",
    "お預かり",
    "現金",
    "クレジット",
    "釣銭",
    "现金",
    "現金",
    "找零",
    "找續",
    "支付宝",
    "微信支付",
    "刷卡",
    "收银",
    "현금",
    "거스름돈",
    "신용카드",
    "카드",
    "승인",
];
const CALLED: &[&str] = &[
    "receipt",
    "tax invoice",
    "invoice",
    "subtotal",
    "sub total",
    "qty",
    "bill no",
    "invoice no",
    "receipt no",
    "transaction",
    "terminal",
    "till",
    "register",
    "thank you",
    "docket",
    "quittung",
    "beleg",
    "kassenbon",
    "kassenbeleg",
    "rechnung",
    "bon",
    "bon nr",
    "zwischensumme",
    "kasse",
    "vielen dank",
    "tse",
    "kundenbeleg",
    "ticket",
    "ticket de caisse",
    "facture",
    "recu",
    "sous total",
    "caisse",
    "merci de votre visite",
    "factura",
    "factura simplificada",
    "recibo",
    "gracias por su compra",
    "caja",
    "ricevuta",
    "scontrino",
    "fattura",
    "documento commerciale",
    "subtotale",
    "cassa",
    "arrivederci",
    "kassabon",
    "bonnetje",
    "subtotaal",
    "factuur",
    "kassa",
    "cupom fiscal",
    "nota fiscal",
    "caixa",
    "fatura",
    "kvitto",
    "delsumma",
    "org nr",
    "kvittering",
    "bilag",
    "kuitti",
    "valisumma",
    "ostokset",
    "paragon",
    "paragon fiskalny",
    "faktura",
    "sprzedaz opodatkowana",
    "uctenka",
    "zjednoduseny danovy doklad",
    "danovy doklad",
    "pokladna",
    "pokladnicny doklad",
    "nyugta",
    "szamla",
    "reszosszeg",
    "bon fiscal",
    "chitanta",
    "subtotal",
    "fis",
    "fisi",
    "fis no",
    "ara toplam",
    "e arsiv fatura",
    "racun",
    "medusuma",
    "arve",
    "ceks",
    "kvitas",
    "struk",
    "nota",
    "hoa don",
    "phieu thanh toan",
    "resit",
    "чек",
    "кассовый чек",
    "кассир",
    "касса",
    "приход",
    "фискальный",
    "чек №",
    "фіскальний чек",
    "касир",
    "каса",
    "дякуємо",
    "спасибо за покупку",
    "касова бележка",
    "фискален бон",
    "фискални рачун",
    "αποδειξη",
    "απόδειξη",
    "領収書",
    "領収証",
    "レシート",
    "小計",
    "点数",
    "レジ",
    "小计",
    "小計",
    "小票",
    "收据",
    "收據",
    "发票",
    "發票",
    "数量",
    "单价",
    "영수증",
    "매출전표",
    "단말기",
    "가맹점",
];

/// Letters that are written without spaces between the words.
pub fn unspaced(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}')
}

/// Is one of them in this (plain) line, as words of their own?
fn says(line: &str, words: &[&str]) -> bool {
    words.iter().any(|w| {
        if w.starts_with(unspaced) {
            return line.contains(w);
        }
        let mut from = 0;
        while let Some(at) = line[from..].find(w) {
            let (a, b) = (from + at, from + at + w.len());
            let own = |c: Option<char>| c.is_none_or(|c| !c.is_alphabetic() || unspaced(c));
            if own(line[..a].chars().next_back()) && own(line[b..].chars().next()) {
                return true;
            }
            from = b;
        }
        false
    })
}

/// Money: "12.50", "1.234,56", "$8", "¥1,200", "1200円".
fn amounts(line: &str) -> usize {
    const SIGNS: &str = "$€£¥₺₽₴₩₹₫zł￥";
    let c: Vec<char> = line.chars().collect();
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let (mut n, mut i) = (0, 0);
    while i < c.len() {
        if !digit(i) {
            i += 1;
            continue;
        }
        let from = i;
        let mut marks = Vec::new();
        while digit(i) || (matches!(c.get(i), Some('.' | ',')) && digit(i + 1)) {
            if !digit(i) {
                marks.push(i);
            }
            i += 1;
        }
        let cents = marks.last().is_some_and(|m| i - m == 3);
        // (a date or a number of a version has more of one kind: 24.12.2026)
        let odd = marks.len() > 1 && i - marks[marks.len() - 2] < 4 + 3 && !cents;
        let near = |k: Option<usize>| {
            k.and_then(|k| c.get(k))
                .is_some_and(|x| SIGNS.contains(*x) || matches!(x, '円' | '元' | '원'))
        };
        let signed = near(from.checked_sub(1)) || near(Some(i));
        // ("12.30" may be the time, but then something follows: 12.30.45, 12.30 Uhr)
        let whole = !c.get(i).is_some_and(|x| x.is_alphabetic() && !unspaced(*x)) || signed;
        let glued = from > 0 && matches!(c[from - 1], ':' | '/') && digit(from.wrapping_sub(2));
        if !odd && !glued && whole && (cents || signed) && i - from <= 13 {
            n += 1;
        }
    }
    n
}

/// "24/12/2026", "2026-12-24", "24.12.26", "14:05".
fn dated(line: &str) -> bool {
    let parts = line.split(|c: char| !(c.is_ascii_digit() || "/.-:".contains(c)));
    parts.into_iter().any(|p| {
        ['/', '.', '-', ':'].into_iter().any(|m| {
            let n: Vec<&str> = p.split(m).collect();
            let fits = |x: &&str, to: u32| {
                (1..=2).contains(&x.len()) && x.parse::<u32>().is_ok_and(|v| v <= to)
            };
            match n[..] {
                [h, min] | [h, min, _] if m == ':' => {
                    fits(&h, 23) && min.len() == 2 && fits(&min, 59)
                }
                [a, b, c] if m != ':' => {
                    let year =
                        |y: &str| y.len() == 4 && (y.starts_with("20") || y.starts_with("19"));
                    (fits(&a, 31) && fits(&b, 31) && (year(c) || c.len() == 2))
                        || (year(a) && fits(&b, 12) && fits(&c, 31))
                }
                _ => false,
            }
        })
    })
}

/// How much of a receipt it has.
fn marks(lines: &[Line]) -> u32 {
    if lines.len() < 5 {
        return 0;
    }
    struct Read {
        plain: String,
        amounts: usize,
        at: [f32; 4],
    }
    let all: Vec<Read> = lines
        .iter()
        .map(|l| Read {
            plain: crate::places::plain(&l.text),
            amounts: amounts(&l.text),
            at: l.at,
        })
        .collect();
    let right = |r: &Read| r.at[0] + r.at[2];
    let middle = |r: &Read| r.at[1] + r.at[3] / 2.0;
    let priced: Vec<&Read> = all.iter().filter(|r| r.amounts > 0).collect();
    if priced.is_empty() {
        return 0;
    }
    // the total, with an amount in its line, beside it, or right below
    let total = all.iter().filter(|t| says(&t.plain, TOTAL)).any(|t| {
        t.amounts > 0
            || priced.iter().any(|p| {
                let down = middle(p) - middle(t);
                down > -t.at[3] && down < t.at[3] * 2.5
            })
    });
    // prices that end at the same place, one below the other
    let column = priced
        .iter()
        .map(|p| {
            let same = |q: &&&Read| (right(q) - right(p)).abs() < 0.03;
            priced.iter().filter(same).count()
        })
        .max()
        .unwrap_or(0);
    let has = |words: &[&str]| all.iter().any(|r| says(&r.plain, words));
    let count = |yes: bool, n: u32| if yes { n } else { 0 };
    count(total, 3)
        + count(has(TAX), 1)
        + count(has(PAID), 1)
        + count(has(CALLED), 1)
        + count(lines.iter().any(|l| dated(&l.text)), 1)
        + count(column >= 3, 1)
        + count(priced.len() >= 2, 1)
}

pub fn is_one(lines: &[Line]) -> bool {
    marks(lines) >= ENOUGH
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines one below the other, as they'd be read; " | " is a gap to the right side.
    fn page(text: &str) -> Vec<Line> {
        let mut out = Vec::new();
        for (n, row) in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .enumerate()
        {
            for (k, t) in row.split(" | ").enumerate() {
                let wide = t.chars().count() as f32 * 0.02;
                let x = if k == 0 { 0.1 } else { 0.9 - wide };
                out.push(Line {
                    text: t.into(),
                    at: [x, n as f32 * 0.04, wide, 0.03],
                });
            }
        }
        out
    }

    #[test]
    fn knows_receipts_from_many_countries() {
        for (which, text) in [
            (
                "en",
                "CORNER GROCER\nABN 12 345 678 901\nTAX INVOICE\nMilk 2L | $3.10\nBread | $4.50\nTOTAL | $7.60\nEFTPOS | $7.60\nGST | $0.69\n24/12/2026 14:05",
            ),
            (
                "de",
                "Markt am Platz\nMilch | 1,19\nBrot | 2,49\nSUMME EUR | 3,68\nBar | 5,00\nRückgeld | 1,32\nMwSt 7% | 0,24\n24.12.2026 10:12",
            ),
            (
                "fr",
                "Le Petit Marché\nLait | 1,15 €\nPain | 0,95 €\nTOTAL TTC | 2,10 €\nCarte bancaire | 2,10\nTVA 5,5% | 0,11\nMerci de votre visite",
            ),
            (
                "es",
                "Tienda Sol\nLeche | 1,05\nPan | 0,85\nTOTAL | 1,90 €\nEfectivo | 2,00\nCambio | 0,10\nIVA incluido\n24-12-2026",
            ),
            (
                "it",
                "Forno Rossi\nDOCUMENTO COMMERCIALE\nPane | 2,40\nLatte | 1,60\nTOTALE COMPLESSIVO | 4,00\ndi cui IVA | 0,15\nContanti | 5,00\nResto | 1,00",
            ),
            (
                "pl",
                "Sklep\nPARAGON FISKALNY\nMleko | 3,49\nChleb | 4,99\nSUMA PLN | 8,48\nPTU A | 0,40\nGotówka | 10,00\nReszta | 1,52",
            ),
            (
                "cs",
                "Potraviny\nMléko | 24,90\nChléb | 39,90\nCelkem | 64,80\nHotově | 100,00\nVráceno | 35,20\nDPH 12% | 6,94\n24.12.2026",
            ),
            (
                "tr",
                "MARKET\nSÜT | *32,50\nEKMEK | *15,00\nTOPKDV | *0,47\nTOPLAM | *47,50\nNAKİT | *50,00\nPARA ÜSTÜ | *2,50\nFİŞ NO 12\n24.12.2026",
            ),
            (
                "ru",
                "ООО Ромашка\nКАССОВЫЙ ЧЕК\nМолоко | 89.90\nХлеб | 45.00\nИТОГ | 134.90\nНаличными | 150.00\nСдача | 15.10\nНДС 10% | 12.26\n24.12.26 14:05",
            ),
            (
                "uk",
                "ТОВ Калина\nМолоко | 42,50\nХліб | 28,00\nСУМА | 70,50\nГотівка | 100,00\nРешта | 29,50\nПДВ | 11,75\nФІСКАЛЬНИЙ ЧЕК",
            ),
            (
                "sv",
                "Butiken\nOrg.nr 556000-0000\nMjölk | 14,90\nBröd | 32,50\nTotalt | 47,40\nBankkort | 47,40\nMoms 12% | 5,08\n2026-12-24",
            ),
            (
                "ja",
                "まるまる商店\n領収証\n牛乳 | ¥198\nパン | ¥150\n小計 | ¥348\n合計 | ¥375\n(内消費税等 | ¥27)\nお預り | ¥500\nお釣り | ¥125",
            ),
            (
                "zh",
                "便民超市\n销售小票\n牛奶 | 12.80\n面包 | 8.50\n合计 | 21.30\n现金 | 30.00\n找零 | 8.70\n2026-12-24 14:05",
            ),
            (
                "ko",
                "행복마트\n영수증\n우유 | 2,800원\n빵 | 3,500원\n합계 | 6,300원\n부가세 | 573원\n신용카드 | 6,300원\n2026-12-24 14:05",
            ),
        ] {
            assert!(is_one(&page(text)), "{which}: {}", marks(&page(text)));
        }
    }

    #[test]
    fn what_only_looks_a_little_like_one_isnt() {
        for (what, text) in [
            (
                "a menu",
                "LUNCH\nSoup of the day | $9.50\nFish and chips | $18.00\nBurger | $16.50\nKids meals | $10.00\nOpen 11:30 to 14:30\nAsk about our specials",
            ),
            (
                "price tags",
                "SPECIAL\n2 for $5.00\nwas $3.50\nSave $2.00\nper kg | $4.99",
            ),
            (
                "a street sign",
                "STOP\nNo entry\nBuses excepted\n7:00 am to 9:00 am\nMon to Fri",
            ),
            (
                "a boarding pass",
                "BOARDING PASS\nBNE to AKL\nFlight 135 | Gate 82\nSeat 14A\n24/12/2026 | 09:35\nTotal bags 1",
            ),
            (
                "a page",
                "The total was more than\nanyone had thought, and the\ncashier paid for the change\nin cash. On 24/12/2026 they\nwrote the register again.\nThank you, she said.",
            ),
            (
                "a scoreboard",
                "HOME | AWAY\n12 | 8\nTOTAL | 20\nQuarter 3\nTime 04:35\nVISA cup",
            ),
            (
                "a screenshot of a chat",
                "Alex\nAre we still on for 6:30?\nYes! It's $20 each\n14:05\nI'll bring cash\nGreat",
            ),
        ] {
            assert!(!is_one(&page(text)), "{what}: {}", marks(&page(text)));
        }
        assert!(!is_one(&[]));
    }

    #[test]
    fn money_dates_and_words_are_told_apart() {
        for (t, n) in [
            ("12.50", 1),
            ("1.234,56", 1),
            ("2 x 3,50 7,00", 2),
            ("$8", 1),
            ("¥1,200", 1),
            ("1200円", 1),
            ("24.12.2026", 0),
            ("14:05", 0),
            ("v1.2.3", 0),
            ("0400 123 456", 0),
            ("3,500원", 1),
            ("1.5kg", 0),
        ] {
            assert_eq!(amounts(t), n, "{t}");
        }
        assert!(
            dated("on 24/12/2026")
                && dated("2026-12-24")
                && dated("24.12.26 x")
                && dated("at 14:05")
        );
        assert!(!dated("12.50") && !dated("99:99") && !dated("1-800-555"));
        assert!(
            says("sub total 3", &["total"])
                && !says("totally", &["total"])
                && says("本日合計額", &["合計"])
        );
    }
}
