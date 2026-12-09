# valgrind cannot run on hosts whose glibc is built for newer CPU levels
# (CachyOS znver4 / x86-64-v4: AVX-512 in the dynamic loader dies with
# SIGILL). Arch's generic glibc is the same version line, so the host's
# Music Server binary runs here unchanged.
FROM archlinux:latest
RUN pacman -Syu --noconfirm --needed valgrind ffmpeg && pacman -Scc --noconfirm
# valgrind needs glibc's symbols for its mandatory redirections; fetch them
# once into the image, readable by the unprivileged user the run uses.
ENV DEBUGINFOD_URLS=https://debuginfod.archlinux.org \
	DEBUGINFOD_CACHE_PATH=/opt/debuginfod
RUN valgrind -q /bin/true && chmod -R a+rwX /opt/debuginfod
