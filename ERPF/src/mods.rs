//! Finds the loaded mods that have a config, and edits those configs. Every DLL loaded into the game counts, wherever it
//! was loaded from, so this works the same under Mod Engine 3 and Elden Mod Loader.
use std::{
    ffi::{CStr, CString, c_char},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::channel,
    time::{Duration, Instant, SystemTime},
};

use elden_common::{log, module};
use erpf_core::{Doc, Format, Schema, Value, label, page};
use windows::{
    Win32::{
        Foundation::HMODULE,
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            ProcessStatus::K32EnumProcessModules,
            Threading::GetCurrentProcess,
        },
    },
    core::{HSTRING, s, w},
};

/// How long looking for the mods may take once the wait for late DLLs is over.
const ANSWER: Duration = Duration::from_millis(200);

/// See `include/ERPF.h`.
type OnConfigChanged = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char) -> i32;
type SchemaFn = unsafe extern "C" fn() -> *const c_char;

pub struct Mod {
    pub name: String,
    pub about: String,
    pub config: PathBuf,
    pub schema: Schema,
    pub doc: Doc,
    /// Takes over changes while the game runs: it has the export, or its config says so.
    pub live: bool,
    callback: Option<OnConfigChanged>,
    /// The values when the game started, by section and key.
    start: Vec<(String, String, Value)>,
    dirty: Vec<(String, String)>,
    modified: Option<SystemTime>,
}

/// The DLLs that lie beside ERPF and aren't loaded yet. Elden Mod Loader loads the DLLs of its folder one per second in
/// the order of their names, so mods arrive after ERPF there. Under Mod Engine 3 ERPF has a folder of its own and this
/// is empty.
pub fn not_loaded() -> Vec<String> {
    let own = module::own_path();
    let Some(folder) = own.parent() else { return Vec::new() };
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")))
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|name| !is_loaded(&HSTRING::from(name.as_str())))
        .collect()
}

/// The mods once more, after the DLLs in `late` were loaded or `until` has come. Without an answer by then it stays with
/// `early`: asking Windows for a module waits as long as another DLL is being loaded, which can take seconds, and
/// ERNativeUI takes pages only for a short time.
pub fn with_late(early: Vec<Mod>, late: Vec<String>, leave_out: Vec<String>, until: Instant) -> Vec<Mod> {
    if late.is_empty() {
        return early;
    }
    let (send, receive) = channel();
    let count = late.len();
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut late: Vec<HSTRING> = late.iter().map(|name| HSTRING::from(name.as_str())).collect();
        while !late.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            late.retain(|name| !is_loaded(name));
        }
        log!("waited {} ms for {count} DLLs beside ERPF that weren't loaded yet", start.elapsed().as_millis());
        for name in &late {
            log!("{name} wasn't loaded in time: if it has settings, they aren't in Mod Options. A load order before ERPF helps");
        }
        let _ = send.send(find(&leave_out));
    });
    let left = until.saturating_duration_since(Instant::now()) + ANSWER;
    receive.recv_timeout(left).unwrap_or_else(|_| {
        log!("the mods loaded after ERPF took too long: only those loaded before it are in Mod Options. A load order before ERPF helps");
        early
    })
}

fn is_loaded(name: &HSTRING) -> bool {
    // SAFETY: a valid name that ends with a zero.
    unsafe { GetModuleHandleW(name) }.is_ok()
}

/// Every mod with a config that can be shown, ERPF's own first, then by name.
pub fn find(leave_out: &[String]) -> Vec<Mod> {
    let modules = loaded_modules();
    let guard = OddNameGuard::find(&modules);
    let own = module::own_path();
    let mut list: Vec<Mod> = modules
        .iter()
        .filter(|(_, dll)| *dll != own)
        .filter_map(|(module, dll)| {
            let stem = dll.file_stem()?.to_string_lossy().into_owned();
            if leave_out.iter().any(|n| n.eq_ignore_ascii_case(&stem)) {
                return None;
            }
            let found = Mod::probe(*module, dll, &stem)?;
            if let Some(reason) = guard.reason(&found.config) {
                log!("{} is left out: {reason}", found.name);
                return None;
            }
            log!("{}: {} settings in {}", found.name, found.doc.entries.len(), found.config.display());
            Some(found)
        })
        .collect();
    list.sort_by_key(|m| m.name.to_lowercase());
    list
}

impl Mod {
    fn probe(module: HMODULE, dll: &Path, stem: &str) -> Option<Self> {
        // SAFETY: the module is loaded, and the names are null-terminated.
        let (schema_fn, callback) = unsafe {
            (GetProcAddress(module, s!("ERPF_Schema")), GetProcAddress(module, s!("ERPF_OnConfigChanged")))
        };
        // SAFETY: the API documents these signatures.
        let schema_fn: Option<SchemaFn> = schema_fn.map(|f| unsafe { std::mem::transmute(f) });
        let callback: Option<OnConfigChanged> = callback.map(|f| unsafe { std::mem::transmute(f) });
        let folder = dll.parent()?;

        let mut sources = Vec::new();
        if let Some(schema_fn) = schema_fn {
            // SAFETY: documented to return a null-terminated string that outlives the game.
            let text = unsafe { schema_fn() };
            if !text.is_null() {
                sources.push(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned());
            }
        }
        if let Ok(text) = fs::read_to_string(folder.join(format!("{stem}.options.toml"))) {
            sources.push(text);
        }
        let refs: Vec<&str> = sources.iter().map(String::as_str).collect();
        let schema = Schema::parse(&refs).unwrap_or_else(|e| {
            log!("{stem}: its schema has an error: {e}");
            Schema::default()
        });
        let config = match &schema.config {
            Some(relative) => Some(folder.join(relative)).filter(|p| p.is_file()),
            None => config_of(folder, stem),
        }?;
        if schema.hidden || (sources.is_empty() && has_own_page(dll, stem)) {
            log!("{stem} has a page of its own");
            return None;
        }
        let modified = modified(&config);
        let doc = read(&config)?;
        if doc.entries.is_empty() {
            return None;
        }
        Some(Self {
            name: schema.name.clone().or_else(|| page::name_from(&doc.header, stem)).unwrap_or_else(|| label(stem)),
            about: schema.description.clone().unwrap_or_else(|| doc.header.clone()),
            live: callback.is_some() || page::reloads_itself(&doc.header),
            start: doc.entries.iter().map(|e| (e.section.clone(), e.key.clone(), e.value.clone())).collect(),
            config,
            schema,
            doc,
            callback,
            dirty: Vec::new(),
            modified,
        })
    }

    pub fn needs_restart(&self, section: &str, key: &str) -> bool {
        self.schema.option(section, key).restart.or(self.schema.restart).unwrap_or(!self.live)
    }

    pub fn value(&self, section: &str, key: &str) -> Option<&Value> {
        self.doc.find(section, key).map(|i| &self.doc.entries[i].value)
    }

    pub fn start_value(&self, section: &str, key: &str) -> Option<&Value> {
        self.start.iter().find(|(s, k, _)| s == section && k == key).map(|(.., v)| v)
    }

    pub fn default_value(&self, section: &str, key: &str) -> Option<Value> {
        self.schema.option(section, key).default_value(self.value(section, key)?)
    }

    /// What a preset sets an option to.
    pub fn preset_value(&self, preset: usize, section: &str, key: &str) -> Option<Value> {
        self.schema.presets.get(preset)?.value(section, key, self.value(section, key)?)
    }

    /// Changes an option in memory; `save` writes it.
    pub fn set(&mut self, section: &str, key: &str, value: &Value) -> bool {
        let Some(index) = self.doc.find(section, key) else { return false };
        if self.doc.entries[index].value == *value {
            return false;
        }
        let ok = self.doc.set(index, value);
        if ok && !self.dirty.iter().any(|(s, k)| s == section && k == key) {
            self.dirty.push((section.to_owned(), key.to_owned()));
        }
        ok
    }

    /// Writes the config and tells the mod which options changed.
    pub fn save(&mut self) {
        if self.dirty.is_empty() {
            return;
        }
        let dirty = std::mem::take(&mut self.dirty);
        // Somebody else may have changed other options in the meantime.
        if modified(&self.config) != self.modified && let Some(mut fresh) = read(&self.config) {
            for (section, key) in &dirty {
                if let (Some(from), Some(to)) = (self.doc.find(section, key), fresh.find(section, key)) {
                    fresh.set(to, &self.doc.entries[from].value);
                }
            }
            self.doc = fresh;
        }
        if let Err(e) = fs::write(&self.config, self.doc.to_text()) {
            log!("{} can't be written: {e}", self.config.display());
            return;
        }
        self.modified = modified(&self.config);
        for (section, key) in dirty {
            let Some(value) = self.value(&section, &key).map(Value::to_text) else { continue };
            let live = self.callback.is_some_and(|f| tell(f, &self.config, &section, &key, &value));
            log!("{}: [{section}] {key} = {value}{}", self.name, if live { ", in effect" } else { "" });
        }
    }

    /// Reads the file again if it was changed outside the menu. Returns whether it was.
    pub fn refresh(&mut self) -> bool {
        let now = modified(&self.config);
        if now.is_none() || now == self.modified {
            return false;
        }
        self.modified = now;
        let Some(doc) = read(&self.config) else { return false };
        self.doc = doc;
        true
    }
}

fn tell(callback: OnConfigChanged, config: &Path, section: &str, key: &str, value: &str) -> bool {
    let text = |s: &str| CString::new(s.replace('\0', "")).unwrap_or_default();
    let (path, section, key, value) = (text(&config.to_string_lossy()), text(section), text(key), text(value));
    // SAFETY: the mod exported this function with the documented signature, and the strings live until it returns.
    unsafe { callback(path.as_ptr(), section.as_ptr(), key.as_ptr(), value.as_ptr()) != 0 }
}

fn read(path: &Path) -> Option<Doc> {
    let format = Format::from_extension(&path.extension()?.to_string_lossy())?;
    let text = fs::read(path).ok()?;
    let Ok(text) = String::from_utf8(text) else {
        log!("{} isn't UTF-8 text", path.display());
        return None;
    };
    Doc::parse(&text, format).map_err(|e| log!("{} has an error: {e}", path.display())).ok()
}

/// The places where mods keep their settings: next to the DLL under its name, or in a folder with its name.
fn config_of(folder: &Path, stem: &str) -> Option<PathBuf> {
    let own = folder.join(stem);
    let mut places = Vec::new();
    for ext in ["toml", "ini", "cfg"] {
        places.push(folder.join(format!("{stem}.{ext}")));
        places.push(folder.join(format!("{stem}_config.{ext}")));
        places.push(folder.join(format!("{stem}.config.{ext}")));
        places.push(own.join(format!("config.{ext}")));
        places.push(own.join(format!("{stem}.{ext}")));
        places.push(own.join(format!("settings.{ext}")));
    }
    if let Some(found) = places.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    // Alone in a folder of its own: any single config there is its own.
    let files = |of: &Path, ext: &[&str]| -> Vec<PathBuf> {
        fs::read_dir(of)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| ext.iter().any(|x| e.eq_ignore_ascii_case(x))))
            .collect()
    };
    if files(folder, &["dll"]).len() == 1 {
        let mut found = files(folder, &["toml", "ini"]);
        if found.len() == 1 {
            return found.pop();
        }
    }
    None
}

/// Mods that use ERNativeUI themselves already have their settings in the game's menu.
fn has_own_page(dll: &Path, stem: &str) -> bool {
    if stem.eq_ignore_ascii_case("ERNativeUI") {
        return false;
    }
    let needle = b"ERUI_GetApi";
    fs::read(dll).is_ok_and(|data| data.windows(needle.len()).any(|w| w == needle))
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Every DLL in the process except Windows' own and the game's.
fn loaded_modules() -> Vec<(HMODULE, PathBuf)> {
    let mut modules = vec![HMODULE::default(); 1024];
    let mut needed = 0u32;
    let size = (modules.len() * size_of::<HMODULE>()) as u32;
    // SAFETY: the buffer holds `size` bytes.
    let ok = unsafe { K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size, &mut needed) };
    if !ok.as_bool() {
        return Vec::new();
    }
    modules.truncate((needed as usize / size_of::<HMODULE>()).min(modules.len()));
    let windows_dir = std::env::var("SystemRoot").or_else(|_| std::env::var("windir")).unwrap_or_else(|_| "C:\\windows".into()).to_lowercase();
    let game_dir = modules.first().map(|m| module::path_of(*m)).and_then(|p| p.parent().map(Path::to_owned));
    modules
        .into_iter()
        .skip(1) // the game's exe
        .map(|m| (m, module::path_of(m)))
        .filter(|(_, path)| {
            let lower = path.to_string_lossy().to_lowercase();
            !lower.is_empty() && !lower.starts_with(&windows_dir) && path.parent() != game_dir.as_deref()
        })
        .collect()
}

/// UltimatePassiveRegeneration watches its folder, and on Wine its watcher aborts the whole game when a file there with
/// an odd-length name changes. Those files are left alone when both are present.
struct OddNameGuard {
    folder: Option<PathBuf>,
}

impl OddNameGuard {
    fn find(modules: &[(HMODULE, PathBuf)]) -> Self {
        // SAFETY: ntdll is always loaded; Wine's has this export and Windows' doesn't.
        let wine = unsafe { GetModuleHandleW(w!("ntdll.dll")) }
            .is_ok_and(|ntdll| unsafe { GetProcAddress(ntdll, s!("wine_get_version")) }.is_some());
        let folder = wine
            .then(|| {
                modules.iter().find(|(_, p)| p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase().contains("passiveregen"))
            })
            .flatten()
            .and_then(|(_, p)| p.parent().map(Path::to_owned));
        Self { folder }
    }

    fn reason(&self, config: &Path) -> Option<&'static str> {
        let folder = self.folder.as_ref()?;
        let odd = config.file_name()?.to_string_lossy().encode_utf16().count() % 2 == 1;
        (odd && config.starts_with(folder))
            .then_some("UltimatePassiveRegeneration watches this folder, and on Wine it crashes the game when such a file changes")
    }
}
