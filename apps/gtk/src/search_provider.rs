//! GNOME Shell's search, answered from the indexes of the local vaults accent has opened lately
//! (`accent --search-provider`). D-Bus starts this process for the shell
//! (`data/io.github.stroblme.Accent.SearchProvider.service.in`, registered with the shell by
//! `data/io.github.stroblme.Accent.search-provider.ini`). It never starts GTK, reads each index
//! without writing to it, and ends once nobody has asked anything for a while.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use accent_api::{Config, SearchHit};
use accent_core::index::{Index, default_db_path};
use gtk::prelude::*;
use gtk::{gio, glib};

/// A name under the app's id, which a Flatpak may own, and the path that goes with it.
const NAME: &str = "io.github.stroblme.Accent.SearchProvider";
const PATH: &str = "/io/github/stroblme/Accent/SearchProvider";

/// How long the process stays once the last question has been answered, in milliseconds.
const IDLE: u32 = 30_000;

/// The files a vault answers with at most: the shell shows five rows of a provider.
const FILES: usize = 5;

/// What the shell calls (gnome-shell's `data/dbus-interfaces/org.gnome.ShellSearchProvider2.xml`).
const INTERFACE: &str = r#"<node>
  <interface name="org.gnome.Shell.SearchProvider2">
    <method name="GetInitialResultSet">
      <arg type="as" name="terms" direction="in"/>
      <arg type="as" name="results" direction="out"/>
    </method>
    <method name="GetSubsearchResultSet">
      <arg type="as" name="previous_results" direction="in"/>
      <arg type="as" name="terms" direction="in"/>
      <arg type="as" name="results" direction="out"/>
    </method>
    <method name="GetResultMetas">
      <arg type="as" name="identifiers" direction="in"/>
      <arg type="aa{sv}" name="metas" direction="out"/>
    </method>
    <method name="ActivateResult">
      <arg type="s" name="identifier" direction="in"/>
      <arg type="as" name="terms" direction="in"/>
      <arg type="u" name="timestamp" direction="in"/>
    </method>
    <method name="LaunchSearch">
      <arg type="as" name="terms" direction="in"/>
      <arg type="u" name="timestamp" direction="in"/>
    </method>
  </interface>
</node>"#;

/// The rows the last searches found, by the id the shell knows each by, so that the metas it asks
/// for next say what matched.
type Found = Rc<RefCell<HashMap<String, (PathBuf, SearchHit)>>>;

/// `accent --search-provider`: serve the shell until it goes quiet. `None` for any other
/// command line.
pub fn command(mut args: impl Iterator<Item = OsString>) -> Option<glib::ExitCode> {
    if args.nth(1)? != "--search-provider" {
        return None;
    }
    let app = gio::Application::new(Some(NAME), gio::ApplicationFlags::IS_SERVICE);
    app.set_inactivity_timeout(IDLE);
    app.connect_startup(|app| {
        if let Err(e) = register(app) {
            eprintln!("accent: cannot serve GNOME's search: {e}");
        }
    });
    Some(app.run_with_args(&["accent"]))
}

fn register(app: &gio::Application) -> Result<(), glib::Error> {
    let connection = app
        .dbus_connection()
        .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::NotConnected, "no session bus"))?;
    let interface = gio::DBusNodeInfo::for_xml(INTERFACE)?
        .lookup_interface("org.gnome.Shell.SearchProvider2")
        .expect("the interface is in its own XML");
    let found = Found::default();
    let app = app.downgrade();
    connection
        .register_object(PATH, &interface)
        .method_call(move |_, _, _, _, method, params, invocation| {
            // Each answer starts the wait for the next question again.
            let _answering = app.upgrade().map(|app| app.hold());
            let answer = match method {
                "GetInitialResultSet" => params
                    .get::<(Vec<String>,)>()
                    .map(|(terms,)| (search(&terms, &found),).to_variant()),
                // The new terms searched afresh: what core answers for them is what the
                // shell shows, whatever the earlier answer held.
                "GetSubsearchResultSet" => params
                    .get::<(Vec<String>, Vec<String>)>()
                    .map(|(_, terms)| (search(&terms, &found),).to_variant()),
                "GetResultMetas" => params.get::<(Vec<String>,)>().map(|(ids,)| {
                    let metas: Vec<_> = ids.iter().map(|id| meta(id, &found)).collect();
                    (metas,).to_variant()
                }),
                "ActivateResult" => params.get::<(String, Vec<String>, u32)>().map(|(id, ..)| {
                    if let Some((root, rel)) = parse(&id) {
                        launch(&[root.as_os_str(), OsStr::new(&rel)]);
                    }
                    ().to_variant()
                }),
                // The command line opens no Search pane, so the app opens as a launch with no
                // arguments does: on the vault it was last on.
                "LaunchSearch" => params.get::<(Vec<String>, u32)>().map(|_| {
                    launch(&[]);
                    ().to_variant()
                }),
                _ => None,
            };
            match answer {
                Some(answer) => invocation.return_value(Some(&answer)),
                None => invocation.return_error(gio::DBusError::InvalidArgs, method),
            }
        })
        .build()?;
    Ok(())
}

/// The ids of the files `terms` find, vault by vault, the one opened last first. A vault never
/// indexed, or indexed by an older or a newer accent, answers nothing, and so does a host's.
fn search(terms: &[String], found: &Found) -> Vec<String> {
    let query = terms.join(" ");
    let config = Config::read(&accent_core::config::config_path()).unwrap_or_default();
    let mut ids = Vec::new();
    for root in config
        .recent_vaults
        .iter()
        .filter(|root| root.is_absolute())
    {
        let Ok(index) = Index::open_read_only(&default_db_path(root)) else {
            continue;
        };
        // Rows are occurrences, several to a file, so more are asked for than are kept.
        let Ok(hits) = index.search(&query, 4 * FILES, false) else {
            continue;
        };
        let mut seen = HashSet::new();
        let files = hits
            .into_iter()
            .filter(|hit| seen.insert(hit.rel_path.clone()));
        for hit in files.take(FILES) {
            let Ok(id) = serde_json::to_string(&(root, &hit.rel_path)) else {
                continue;
            };
            found.borrow_mut().insert(id.clone(), (root.clone(), hit));
            ids.push(id);
        }
    }
    ids
}

/// The vault and the file an id names.
fn parse(id: &str) -> Option<(PathBuf, String)> {
    serde_json::from_str(id).ok()
}

/// What the shell shows of the file `id` names: its title or its name, the line that matched or
/// else where it sits, and the icon of its type. A line that holds the name, a heading or a
/// front matter's `title:`, says no more than the name, so the place is said instead.
fn meta(id: &str, found: &Found) -> BTreeMap<String, glib::Variant> {
    let found = found.borrow();
    let (root, rel, hit) = match found.get(id) {
        Some((root, hit)) => (root.clone(), hit.rel_path.clone(), Some(hit)),
        None => {
            let (root, rel) = parse(id).unwrap_or_default();
            (root, rel, None)
        }
    };
    let name = hit
        .and_then(|hit| hit.title.clone())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| file_name(&rel).to_string());
    let line = hit
        .map(|hit| (matched(&hit.snippet), hit.line, hit.page))
        .filter(|(line, ..)| !line.is_empty() && !line.contains(&name));
    let description = match line {
        Some((line, _, Some(page))) => format!("p. {page} · {line}"),
        Some((line, Some(_), None)) => line,
        _ => place(&root, &rel),
    };
    let (kind, _) = gio::content_type_guess(Some(root.join(&rel)), None::<&[u8]>);
    let icon = IconExt::to_string(&gio::content_type_get_icon(&kind));
    let mut meta = BTreeMap::from([
        ("id".to_string(), id.to_variant()),
        ("name".to_string(), name.to_variant()),
        ("description".to_string(), description.to_variant()),
    ]);
    if let Some(icon) = icon {
        meta.insert("gicon".to_string(), icon.as_str().to_variant());
    }
    meta
}

/// A snippet as plain text on one line: its marks around the match gone, as the shell marks the
/// terms itself, and its runs of whitespace one space.
fn matched(snippet: &str) -> String {
    let plain: String = snippet
        .chars()
        .filter(|c| !matches!(c, '«' | '»'))
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where a file sits: its vault's name, and the folder within it ("Notes · projects/2026").
fn place(root: &Path, rel: &str) -> String {
    let vault = root
        .file_name()
        .unwrap_or(root.as_os_str())
        .to_string_lossy();
    match rel.rsplit_once('/') {
        Some((folder, _)) => format!("{vault} · {folder}"),
        None => vault.into_owned(),
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Run accent with `args`, which a window already on the vault takes, or which starts the app on
/// it, and reap it whenever it ends.
fn launch(args: &[&OsStr]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    // As the desktop file's `Exec` starts the app, for a launch that is the first one.
    launcher.setenv("GSK_RENDERER", "cairo", false);
    let argv: Vec<&OsStr> = std::iter::once(exe.as_os_str())
        .chain(args.iter().copied())
        .collect();
    match launcher.spawn(&argv) {
        Ok(child) => child.wait_async(None::<&gio::Cancellable>, |_| {}),
        Err(e) => eprintln!("accent: cannot start accent: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_names_its_vault_and_file_whatever_they_hold() {
        let id = serde_json::to_string(&(Path::new("/srv/My \"Notes\""), "a/b.md")).unwrap();
        assert_eq!(
            parse(&id),
            Some((PathBuf::from("/srv/My \"Notes\""), "a/b.md".to_string()))
        );
        assert_eq!(parse("not an id"), None);
    }

    #[test]
    fn a_row_says_the_match_on_one_line_or_where_the_file_sits() {
        assert_eq!(
            matched("… the «zebra»fish\n  swims …"),
            "… the zebrafish swims …"
        );
        assert_eq!(place(Path::new("/home/me/Notes"), "a.md"), "Notes");
        assert_eq!(
            place(Path::new("/home/me/Notes"), "projects/2026/a.md"),
            "Notes · projects/2026"
        );
    }
}
