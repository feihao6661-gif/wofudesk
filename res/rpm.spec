Name:       wofudesk
Version:    1.5.3
Release:    0
Summary:    RPM package
License:    GPL-3.0
URL:        https://wofule.deep.hk
Vendor:     wofudesk <info@wofule.deep.hk>
Requires:   gtk3 libxcb libXfixes alsa-lib libva2 gstreamer1-plugins-base
Recommends: libayatana-appindicator-gtk3 libxdo

# https://docs.fedoraproject.org/en-US/packaging-guidelines/Scriptlets/

%description
The best open-source remote desktop client software, written in Rust.

%prep
# we have no source, so nothing here

%build
# we have no source, so nothing here

%global __python %{__python3}

%install
mkdir -p %{buildroot}/usr/bin/
mkdir -p %{buildroot}/usr/share/wofudesk/
mkdir -p %{buildroot}/usr/share/wofudesk/files/
mkdir -p %{buildroot}/usr/share/icons/hicolor/256x256/apps/
mkdir -p %{buildroot}/usr/share/icons/hicolor/scalable/apps/
install -m 755 $HBB/target/release/wofudesk %{buildroot}/usr/bin/wofudesk
install $HBB/libsciter-gtk.so %{buildroot}/usr/share/wofudesk/libsciter-gtk.so
install $HBB/res/wofudesk.service %{buildroot}/usr/share/wofudesk/files/
install $HBB/res/128x128@2x.png %{buildroot}/usr/share/icons/hicolor/256x256/apps/wofudesk.png
install $HBB/res/scalable.svg %{buildroot}/usr/share/icons/hicolor/scalable/apps/wofudesk.svg
install $HBB/res/wofudesk.desktop %{buildroot}/usr/share/wofudesk/files/
install $HBB/res/wofudesk-link.desktop %{buildroot}/usr/share/wofudesk/files/

%files
/usr/bin/wofudesk
/usr/share/wofudesk/libsciter-gtk.so
/usr/share/wofudesk/files/wofudesk.service
/usr/share/icons/hicolor/256x256/apps/wofudesk.png
/usr/share/icons/hicolor/scalable/apps/wofudesk.svg
/usr/share/wofudesk/files/wofudesk.desktop
/usr/share/wofudesk/files/wofudesk-link.desktop
/usr/share/wofudesk/files/__pycache__/*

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
    rm /usr/share/applications/wofudesk.desktop || true
    rm /usr/share/applications/wofudesk-link.desktop || true
    update-desktop-database
  ;;
  1)
    # for upgrade
  ;;
esac
