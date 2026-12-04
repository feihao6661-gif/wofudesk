Name:       wofudesk
Version:    1.5.3
Release:    0
Summary:    RPM package
License:    GPL-3.0
URL:        https://wofule.deep.hk
Vendor:     wofudesk <info@wofule.deep.hk>
Requires:   gtk3 libxcb1 libXfixes3 alsa-utils libXtst6 libva2 gstreamer-plugins-base gstreamer-plugin-pipewire
Recommends: libayatana-appindicator3-1 xdotool
Provides:   libdesktop_drop_plugin.so()(64bit), libdesktop_multi_window_plugin.so()(64bit), libfile_selector_linux_plugin.so()(64bit), libflutter_custom_cursor_plugin.so()(64bit), libflutter_linux_gtk.so()(64bit), libscreen_retriever_plugin.so()(64bit), libtray_manager_plugin.so()(64bit), liburl_launcher_linux_plugin.so()(64bit), libwindow_manager_plugin.so()(64bit), libwindow_size_plugin.so()(64bit), libtexture_rgba_renderer_plugin.so()(64bit)

# https://docs.fedoraproject.org/en-US/packaging-guidelines/Scriptlets/

%description
The best open-source remote desktop client software, written in Rust.

%prep
# we have no source, so nothing here

%build
# we have no source, so nothing here

# %global __python %{__python3}

%install

mkdir -p "%{buildroot}/usr/share/wofudesk" && cp -r ${HBB}/flutter/build/linux/x64/release/bundle/* -t "%{buildroot}/usr/share/wofudesk"
mkdir -p "%{buildroot}/usr/bin"
install -Dm 644 $HBB/res/wofudesk.service -t "%{buildroot}/usr/share/wofudesk/files"
install -Dm 644 $HBB/res/wofudesk.desktop -t "%{buildroot}/usr/share/wofudesk/files"
install -Dm 644 $HBB/res/wofudesk-link.desktop -t "%{buildroot}/usr/share/wofudesk/files"
install -Dm 644 $HBB/res/128x128@2x.png "%{buildroot}/usr/share/icons/hicolor/256x256/apps/wofudesk.png"
install -Dm 644 $HBB/res/scalable.svg "%{buildroot}/usr/share/icons/hicolor/scalable/apps/wofudesk.svg"

%files
/usr/share/wofudesk/*
/usr/share/wofudesk/files/wofudesk.service
/usr/share/icons/hicolor/256x256/apps/wofudesk.png
/usr/share/icons/hicolor/scalable/apps/wofudesk.svg
/usr/share/wofudesk/files/wofudesk.desktop
/usr/share/wofudesk/files/wofudesk-link.desktop

%changelog
# let's skip this for now

%pre
# can do something for centos7
case "$1" in
  1)
    # for install
  ;;
  2)
    # for upgrade
    systemctl stop wofudesk || true
  ;;
esac

%post
cp /usr/share/wofudesk/files/wofudesk.service /etc/systemd/system/wofudesk.service
cp /usr/share/wofudesk/files/wofudesk.desktop /usr/share/applications/
cp /usr/share/wofudesk/files/wofudesk-link.desktop /usr/share/applications/
ln -sf /usr/share/wofudesk/wofudesk /usr/bin/wofudesk
systemctl daemon-reload
systemctl enable wofudesk
systemctl start wofudesk
update-desktop-database

%preun
case "$1" in
  0)
    # for uninstall
    systemctl stop wofudesk || true
    systemctl disable wofudesk || true
    rm /etc/systemd/system/wofudesk.service || true
  ;;
  1)
    # for upgrade
  ;;
esac

%postun
case "$1" in
  0)
    # for uninstall
    rm /usr/bin/wofudesk || true
    rmdir /usr/lib/wofudesk || true
    rmdir /usr/local/wofudesk || true
    rmdir /usr/share/wofudesk || true
    rm /usr/share/applications/wofudesk.desktop || true
    rm /usr/share/applications/wofudesk-link.desktop || true
    update-desktop-database
  ;;
  1)
    # for upgrade
    rmdir /usr/lib/wofudesk || true
    rmdir /usr/local/wofudesk || true
  ;;
esac
