# Package the same stripped executable and pinned PDFium as the Debian build.
# Do not strip the private library again or register it as a system provider.
%global _build_id_links none
%global __os_install_post %{nil}
%global __provides_exclude_from ^/usr/lib/pdf-reader/.*$

Name:           pdf-reader
Version:        %{reader_version}
Release:        1
Summary:        Lightweight tabbed PDF viewer
License:        LicenseRef-PDF-Reader
URL:            https://github.com/Hunlongyu/PDF-Reader
ExclusiveArch:  x86_64 aarch64
Requires:       gtk4 >= 4.14
Requires:       glibc >= 2.39
Requires:       xdg-utils

%description
Read PDF documents with page thumbnails, outlines and full-text search.

%install
mkdir -p "%{buildroot}"
cp -a "$READER_ROOT/usr" "%{buildroot}/"

%files
%defattr(-,root,root,-)
/usr/bin/pdf-reader
/usr/lib/pdf-reader
/usr/share/applications/org.hunlongyu.leafreader.desktop
/usr/share/icons/hicolor/scalable/apps/org.hunlongyu.leafreader.svg
