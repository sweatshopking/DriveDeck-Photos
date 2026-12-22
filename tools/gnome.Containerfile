# The GNOME for tools/gnome-shot.sh:  podman build -t ddp-gnome2 -f tools/gnome.Containerfile tools
FROM docker.io/library/archlinux:latest
RUN pacman -Syu --noconfirm --needed gnome-shell nautilus mesa libheif mpv libraw wl-clipboard xdg-desktop-portal-gnome ttf-dejavu gdm python-dbusmock evolution-data-server && pacman -Scc --noconfirm
