# `make rpm` packs the tree `make install` staged, so nothing here builds. rpm names the library
# behind each soname the binaries link by itself.
Name:           accent
Version:        %{ver}
Release:        1%{?dist}
Summary:        Markdown and PDF knowledge editor
License:        GPL-3.0-or-later
URL:            https://github.com/stroblme/accent
# libsoup's HTTPS, which no linked library names.
Requires:       glib-networking
Recommends:     git
Recommends:     openssh-clients

# No stripping and no debuginfo split of rpm's own: `make install` has stripped the app's binaries,
# their symbols kept beside the tree (`make pkgroot`) for the debuginfo package below, and each
# server's archive is bound to the server's exact bytes (build-aux/compress-server.py). libpdfium is
# the app's own, not one for other packages to link.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global __provides_exclude_from ^/usr/lib/accent/

%description
Accent edits markdown and views PDFs over a vault of plain files, with wikilinks, tags,
backlinks and full-text search.

# What rpm's own debuginfo template makes: named for this exact build, requiring nothing, and
# providing `debuginfo(build-id)` for each file under .build-id. Those are the symbol files
# themselves, as Debian has them, since rpmbuild links them there only beside a split of its own.
%package debuginfo
Summary:        Debug information for package %{name}
AutoReq:        0

%description debuginfo
This package provides debug information for package %{name}.
Debug information is useful when developing applications that use this
package or when debugging this package.

%install
cp -a %{pkgroot}/. %{pkgroot}-debug/. %{buildroot}

%files
%license LICENSE
/usr/bin/accent
/usr/bin/accent-cli
/usr/lib/accent/
/usr/share/applications/io.github.stroblme.Accent.desktop
/usr/share/metainfo/io.github.stroblme.Accent.metainfo.xml
/usr/share/gnome-shell/search-providers/io.github.stroblme.Accent.search-provider.ini
/usr/share/dbus-1/services/io.github.stroblme.Accent.SearchProvider.service
/usr/share/icons/hicolor/*/apps/io.github.stroblme.Accent*.svg

# Folders as `install` makes them, whatever the umask `make pkgroot` ran under.
%files debuginfo
%defattr(-,root,root,755)
/usr/lib/debug/.build-id/
