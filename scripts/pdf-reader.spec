# Package the same stripped executable and pinned PDFium as the Debian build.
# Do not strip the private library again or register it as a system provider.
%global _build_id_links none
%global __os_install_post %{nil}
%global __provides_exclude_from ^/usr/lib/%{reader_name}/.*$

Name:           %{reader_name}
Version:        %{reader_version}
Release:        1
Summary:        Lightweight tabbed PDF viewer
License:        LicenseRef-PDF-Reader
URL:            https://github.com/Hunlongyu/PDF-Reader
ExclusiveArch:  x86_64 aarch64
Requires:       gtk4 >= 4.14
Requires:       glibc >= 2.39
Requires:       xdg-utils
Requires:       /usr/bin/lp
%if "%{reader_name}" == "pdf-reader-pro"
Requires:       openssl-libs >= 3
Requires:       ca-certificates
Requires:       /usr/bin/secret-tool
%endif

%description
Read PDF documents with page thumbnails, outlines and full-text search.

%install
mkdir -p "%{buildroot}"
cp -a "$READER_ROOT/usr" "%{buildroot}/"

%files
%defattr(-,root,root,-)
/usr/bin/%{name}
/usr/lib/%{name}
/usr/share/applications/%{reader_id}.desktop
/usr/share/icons/hicolor/scalable/apps/%{reader_id}.svg
