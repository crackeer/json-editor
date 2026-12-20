#!/usr/bin/env bash
# 打包 Linux 发行包：release 构建 → 组装 FHS 目录 → 生成 DEB / RPM / AppImage
# 用法：./scripts/package-linux.sh [deb] [rpm] [appimage]（省略参数则全部打包）
# 依赖：cargo；dpkg-deb（deb）；rpmbuild（rpm）；appimagetool（appimage）
set -euo pipefail

PKG_NAME="json-editor"
APP_NAME="JSON 编辑器"
SUMMARY="JSON 编辑器"
DESCRIPTION="多标签 JSON 编辑、格式化、压缩、对比、导入导出与 SQL 生成。"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
DIST_DIR="$ROOT_DIR/dist"
PAYLOAD_DIR="$DIST_DIR/linux-payload"
BIN_PATH="$ROOT_DIR/target/release/$PKG_NAME"
ICON_PATH="$ROOT_DIR/assets/AppIcon.png"
ICON_SIZE="1024x1024"

ARCH="$(uname -m)"
case "$ARCH" in
    x86_64 | amd64)
        DEB_ARCH="amd64"
        RPM_ARCH="x86_64"
        ;;
    aarch64 | arm64)
        DEB_ARCH="arm64"
        RPM_ARCH="aarch64"
        ;;
    *)
        DEB_ARCH="$ARCH"
        RPM_ARCH="$ARCH"
        ;;
esac

DEB_DEPENDS="libc6, libfontconfig1, libxkbcommon0, libx11-6, libwayland-client0"
DEB_RECOMMENDS="libvulkan1, mesa-vulkan-drivers"

IS_LINUX=0
[ "$(uname -s)" = "Linux" ] && IS_LINUX=1

TARGETS=("$@")
[ ${#TARGETS[@]} -eq 0 ] && TARGETS=(deb rpm appimage)

write_desktop_file() {
    cat >"$1" <<EOF
[Desktop Entry]
Type=Application
Name=$APP_NAME
Comment=$DESCRIPTION
Exec=$PKG_NAME
Icon=$PKG_NAME
Terminal=false
Categories=Development;Utility;
Keywords=json;editor;
StartupWMClass=$PKG_NAME
EOF
}

build_binary() {
    echo "==> 构建 release（v${VERSION}）"
    cargo build --release
}

# 组装 deb/rpm 共用的 FHS 目录
build_payload() {
    [ -x "$BIN_PATH" ] || build_binary
    echo "==> 组装安装目录"
    rm -rf "$PAYLOAD_DIR"
    mkdir -p "$PAYLOAD_DIR/usr/bin" \
        "$PAYLOAD_DIR/usr/share/applications" \
        "$PAYLOAD_DIR/usr/share/icons/hicolor/$ICON_SIZE/apps"
    install -m 755 "$BIN_PATH" "$PAYLOAD_DIR/usr/bin/$PKG_NAME"
    install -m 644 "$ICON_PATH" "$PAYLOAD_DIR/usr/share/icons/hicolor/$ICON_SIZE/apps/$PKG_NAME.png"
    write_desktop_file "$PAYLOAD_DIR/usr/share/applications/$PKG_NAME.desktop"
    chmod 644 "$PAYLOAD_DIR/usr/share/applications/$PKG_NAME.desktop"
}

build_deb() {
    if [ "$IS_LINUX" -ne 1 ]; then
        echo "跳过 DEB：需要在 Linux 上打包"
        return 0
    fi
    command -v dpkg-deb >/dev/null 2>&1 || {
        echo "错误：未找到 dpkg-deb，请安装 dpkg-dev"
        exit 1
    }

    build_payload
    local deb_root="$DIST_DIR/deb-root"
    local deb_path="$DIST_DIR/${PKG_NAME}_${VERSION}_${DEB_ARCH}.deb"
    rm -rf "$deb_root"
    mkdir -p "$deb_root"
    cp -a "$PAYLOAD_DIR/." "$deb_root/"
    mkdir -p "$deb_root/DEBIAN"

    local installed_size
    installed_size="$(du -sk "$PAYLOAD_DIR" | cut -f1)"

    cat >"$deb_root/DEBIAN/control" <<EOF
Package: $PKG_NAME
Version: $VERSION
Section: editors
Priority: optional
Architecture: $DEB_ARCH
Maintainer: JSON editor maintainers <noreply@localhost>
Installed-Size: $installed_size
Depends: $DEB_DEPENDS
Recommends: $DEB_RECOMMENDS
Description: $SUMMARY
 $DESCRIPTION
EOF
    chmod 644 "$deb_root/DEBIAN/control"

    echo "==> 生成 DEB"
    rm -f "$deb_path"
    dpkg-deb --root-owner-group -Zxz --build "$deb_root" "$deb_path" >/dev/null
    rm -rf "$deb_root"
    DEB_PATH="$deb_path"
}

build_rpm() {
    if [ "$IS_LINUX" -ne 1 ]; then
        echo "跳过 RPM：需要在 Linux 上打包"
        return 0
    fi
    command -v rpmbuild >/dev/null 2>&1 || {
        echo "错误：未找到 rpmbuild，请安装 rpm-build"
        exit 1
    }

    build_payload
    local top_dir="$DIST_DIR/rpmbuild"
    local rpm_path="$DIST_DIR/${PKG_NAME}-${VERSION}-1.${RPM_ARCH}.rpm"
    rm -rf "$top_dir"
    mkdir -p "$top_dir"/{BUILD,BUILDROOT,RPMS,SRPMS,SPECS}

    cat >"$top_dir/SPECS/$PKG_NAME.spec" <<EOF
Name:           $PKG_NAME
Version:        $VERSION
Release:        1
Summary:        $SUMMARY
License:        Proprietary
BuildArch:      $RPM_ARCH
AutoReqProv:    yes

%description
$DESCRIPTION

%install
rm -rf %{buildroot}
mkdir -p %{buildroot}
cp -a $PAYLOAD_DIR/. %{buildroot}/

%files
/usr/bin/$PKG_NAME
/usr/share/applications/$PKG_NAME.desktop
/usr/share/icons/hicolor/$ICON_SIZE/apps/$PKG_NAME.png

%changelog
EOF

    echo "==> 生成 RPM"
    rpmbuild -bb \
        --define "_topdir $top_dir" \
        --define "_binary_payload w9.xzdio" \
        "$top_dir/SPECS/$PKG_NAME.spec" >/dev/null
    rm -f "$rpm_path"
    cp "$top_dir/RPMS/$RPM_ARCH/"*.rpm "$rpm_path"
    rm -rf "$top_dir"
    RPM_PATH="$rpm_path"
}

build_appimage() {
    if [ "$IS_LINUX" -ne 1 ]; then
        echo "跳过 AppImage：需要在 Linux 上打包"
        return 0
    fi
    local tool="${APPIMAGETOOL:-}"
    if [ -z "$tool" ]; then
        tool="$(command -v appimagetool || true)"
    fi
    if [ -z "$tool" ]; then
        echo "错误：未找到 appimagetool，请从 https://github.com/AppImage/appimagetool/releases 下载后用 APPIMAGETOOL=/path/to/appimagetool 指定"
        exit 1
    fi

    [ -x "$BIN_PATH" ] || build_binary
    echo "==> 组装 AppDir"
    local appdir="$DIST_DIR/AppDir"
    local appimage_path="$DIST_DIR/${PKG_NAME}-${VERSION}-${RPM_ARCH}.AppImage"
    rm -rf "$appdir"
    mkdir -p "$appdir/usr/bin" \
        "$appdir/usr/share/applications" \
        "$appdir/usr/share/icons/hicolor/$ICON_SIZE/apps"
    install -m 755 "$BIN_PATH" "$appdir/usr/bin/$PKG_NAME"
    install -m 644 "$ICON_PATH" "$appdir/$PKG_NAME.png"
    install -m 644 "$ICON_PATH" "$appdir/usr/share/icons/hicolor/$ICON_SIZE/apps/$PKG_NAME.png"
    write_desktop_file "$appdir/$PKG_NAME.desktop"
    chmod 644 "$appdir/$PKG_NAME.desktop"
    cp "$appdir/$PKG_NAME.desktop" "$appdir/usr/share/applications/$PKG_NAME.desktop"

    cat >"$appdir/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/json-editor" "$@"
EOF
    chmod 755 "$appdir/AppRun"

    echo "==> 生成 AppImage"
    rm -f "$appimage_path"
    # APPIMAGE_EXTRACT_AND_RUN 让 appimagetool 在缺少 FUSE 的环境下也能运行
    ARCH="$RPM_ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$appdir" "$appimage_path"
    rm -rf "$appdir"
    APPIMAGE_PATH="$appimage_path"
}

for target in "${TARGETS[@]}"; do
    case "$target" in
        deb) build_deb ;;
        rpm) build_rpm ;;
        appimage) build_appimage ;;
        *)
            echo "未知目标：$target（可用：deb rpm appimage）"
            exit 1
            ;;
    esac
done

echo "完成："
for path in "${DEB_PATH:-}" "${RPM_PATH:-}" "${APPIMAGE_PATH:-}"; do
    [ -n "$path" ] && echo "  $path"
done
exit 0