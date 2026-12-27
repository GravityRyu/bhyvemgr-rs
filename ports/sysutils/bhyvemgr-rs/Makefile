PORTNAME=	bhyvemgr-rs
DISTVERSION=	0.2.4
CATEGORIES=	sysutils
# The standalone source archive is built from this workspace (see README.md).
MASTER_SITES=	# local source distfile
DISTFILES=	${DISTNAME}${EXTRACT_SUFX}

MAINTAINER=	ports@FreeBSD.org
COMMENT=	Chinese-language bhyve manager for Wayland

LICENSE=	BSD3CLAUSE
LICENSE_FILE=	${WRKSRC}/LICENSE

ONLY_FOR_ARCHS=	amd64 aarch64
RUN_DEPENDS=	bhyvemgrd>=1.2.0:sysutils/bhyvemgrd
LIB_DEPENDS=	libfontconfig.so:x11-fonts/fontconfig \
		libwayland-client.so:graphics/wayland \
		libxkbcommon.so:x11/libxkbcommon

USES=		cargo desktop-file-utils pkgconfig tar:xz
CARGO_BUILD_ARGS=	--locked --workspace
CARGO_UPDATE_ARGS=	--locked

OPTIONS_DEFINE=	FREERDP NOTOSANS QEMU SWTPM VNC
FREERDP_DESC=	RDP viewer
NOTOSANS_DESC=	Simplified Chinese Noto Sans font
QEMU_DESC=	QCOW2 image conversion
SWTPM_DESC=	Software TPM
VNC_DESC=	TigerVNC viewer
FREERDP_RUN_DEPENDS=	xfreerdp3:net/freerdp3
NOTOSANS_RUN_DEPENDS=	noto-sans-sc>0:x11-fonts/noto-sans-sc
QEMU_RUN_DEPENDS=	qemu-img:emulators/qemu@tools
SWTPM_RUN_DEPENDS=	swtpm:sysutils/swtpm
VNC_RUN_DEPENDS=	vncviewer:net/tigervnc-viewer

PLIST_FILES=	bin/bhyvemgr-ui \
		share/applications/bhyvemgr-rs.desktop \
		share/icons/hicolor/scalable/apps/bhyvemgr-rs.svg

.include "Makefile.crates"
.include <bsd.port.options.mk>

.if ${ARCH} == aarch64 && ${OSVERSION} < 1500000
IGNORE=	requires FreeBSD 15 or newer on aarch64
.elif ${ARCH} == aarch64
RUN_DEPENDS+=	u-boot-bhyve-arm64>0:sysutils/u-boot-bhyve-arm64
.else
RUN_DEPENDS+=	bhyve-firmware>0:sysutils/bhyve-firmware
.endif

do-install:
	${INSTALL_PROGRAM} ${CARGO_TARGET_DIR}/release/bhyvemgr-ui ${STAGEDIR}${PREFIX}/bin/
	${MKDIR} ${STAGEDIR}${PREFIX}/share/applications ${STAGEDIR}${PREFIX}/share/icons/hicolor/scalable/apps
	${INSTALL_DATA} ${WRKSRC}/bhyvemgr-rs.desktop ${STAGEDIR}${PREFIX}/share/applications/
	${INSTALL_DATA} ${WRKSRC}/bhyvemgr-rs.svg ${STAGEDIR}${PREFIX}/share/icons/hicolor/scalable/apps/

.include <bsd.port.mk>
