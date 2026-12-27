//! ERNativeUI, the library that puts rows into the game's own menus (https://github.com/Flammrock/ERNativeUI, MIT). Its
//! DLL has to be loaded; this is its C interface, version 1.3, as far as it is used here.
use std::{
    ffi::c_void,
    time::{Duration, Instant},
};

use windows::{
    Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    core::{s, w},
};

const VERSION: u32 = 1 << 16 | 3;
const NOT_READY: u32 = 2;

pub type Page = u64;
pub type Row = u64;

#[repr(C)]
#[derive(Clone, Copy)]
struct Text {
    data: *const u16,
    length: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Id {
    data: *const u8,
    length: u32,
    reserved: u32,
}

/// Text for one call, which copies it.
struct Wide(Vec<u16>);

impl Wide {
    /// Never empty where a text is required, and without what the game can't show.
    fn new(text: &str) -> Self {
        Self(text.chars().filter(|c| *c != '\0').collect::<String>().encode_utf16().collect())
    }

    fn view(&self) -> Text {
        Text { data: self.0.as_ptr(), length: self.0.len() as u32, reserved: 0 }
    }
}

type OnButton = unsafe extern "C" fn(*mut c_void);
type OnValue = unsafe extern "C" fn(*mut c_void, u8);
type OnAlert = unsafe extern "C" fn(*mut c_void, u32, u32);
type OnContext = unsafe extern "C" fn(*mut c_void, *const c_void);

#[repr(C)]
struct ProviderDesc {
    size: u32,
    api_version: u32,
    flags: u32,
    root_priority: i32,
    owner_module: *mut c_void,
    provider_id: Id,
    display_name: Text,
}

#[repr(C)]
struct ButtonDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    callback: Option<OnButton>,
    user_data: *mut c_void,
    enabled: u32,
    reserved: u32,
}

#[repr(C)]
struct ToggleDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    callback: Option<OnValue>,
    user_data: *mut c_void,
    initial_value: u8,
    reserved8: [u8; 3],
    enabled: u32,
}

#[repr(C)]
struct SliderDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    callback: Option<OnContext>,
    user_data: *mut c_void,
    values: *const Text,
    value_count: u32,
    initial_index: u32,
    enabled: u32,
    reserved: u32,
}

#[repr(C)]
struct ChoiceDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    callback: Option<OnValue>,
    user_data: *mut c_void,
    options: *const Text,
    option_count: u32,
    initial_index: u8,
    reserved8: [u8; 3],
}

#[repr(C)]
struct AlertDesc {
    size: u32,
    flags: u32,
    message: Text,
    callback: Option<OnAlert>,
    user_data: *mut c_void,
    buttons: u32,
    placement: u32,
}

#[repr(C)]
struct TextInputDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    initial_value: Text,
    placeholder: Text,
    callback: Option<OnContext>,
    user_data: *mut c_void,
    maximum_length: u32,
    reserved: u32,
}

#[repr(C)]
struct ColorDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    callback: Option<OnContext>,
    user_data: *mut c_void,
    initial_value: [u8; 4],
    enabled: u32,
}

#[repr(C)]
struct SubmenuDesc {
    size: u32,
    flags: u32,
    label: Text,
    help: Text,
    page_title: Text,
    page_help: Text,
    enabled: u32,
    reserved: u32,
}

/// What the callbacks with a context get.
#[repr(C)]
struct SliderContext {
    size: u32,
    flags: u32,
    provider: u64,
    row: u64,
    index: u32,
    value_count: u32,
}

#[repr(C)]
struct TextContext {
    size: u32,
    flags: u32,
    provider: u64,
    row: u64,
    value: Text,
}

#[repr(C)]
struct ColorContext {
    size: u32,
    flags: u32,
    provider: u64,
    row: u64,
    value: [u8; 4],
}

type Unused = Option<unsafe extern "C" fn()>;
type Add<D> = Option<unsafe extern "C" fn(u64, u64, *const D, *mut u64) -> u32>;

#[repr(C)]
#[derive(Clone, Copy)]
struct Api {
    size: u32,
    api_version: u32,
    capabilities: u64,
    register_provider: Option<unsafe extern "C" fn(*const ProviderDesc, *mut u64, *mut u64) -> u32>,
    add_button: Add<ButtonDesc>,
    add_toggle: Add<ToggleDesc>,
    add_slider: Unused,
    add_inline_choice: Add<ChoiceDesc>,
    add_popup_choice: Add<ChoiceDesc>,
    add_submenu: Option<unsafe extern "C" fn(u64, u64, *const SubmenuDesc, *mut u64, *mut u64) -> u32>,
    set_page_presentation: Unused,
    commit_provider: Option<unsafe extern "C" fn(u64) -> u32>,
    abort_provider: Option<unsafe extern "C" fn(u64) -> u32>,
    set_row_value: Option<unsafe extern "C" fn(u64, u64, u8) -> u32>,
    get_row_value: Unused,
    enqueue_alert: Option<unsafe extern "C" fn(u64, *const AlertDesc) -> u32>,
    get_game_language: Unused,
    add_text_input: Add<TextInputDesc>,
    set_text_input_value: Option<unsafe extern "C" fn(u64, u64, *const Text) -> u32>,
    get_text_input_value: Unused,
    add_color_picker: Add<ColorDesc>,
    set_color_picker_value: Option<unsafe extern "C" fn(u64, u64, *const [u8; 4]) -> u32>,
    get_color_picker_value: Unused,
    pages_and_bindings: [Unused; 8],
    storage: [Unused; 10],
    numeric_slider: [Unused; 3],
    add_custom_slider: Add<SliderDesc>,
    set_custom_slider_index: Option<unsafe extern "C" fn(u64, u64, u32) -> u32>,
    get_custom_slider_index: Unused,
    add_tab: Unused,
    add_title_screen_text: Unused,
}

/// The most choices that a row switches by itself. The game's own rows have up to five.
pub const IN_ROW: usize = 8;

/// What a row tells when the player changed it.
pub enum Changed {
    Pressed,
    /// What the player said to a question of `Menu::ask`: yes or no.
    Answer(bool),
    /// Toggle, list or slider: the position.
    Position(usize),
    Text(String),
    Color([u8; 3]),
}

/// Called on ERNativeUI's own thread, for buttons on the game's.
pub type Listener = fn(row: usize, Changed);

/// The menu while it is being built, and later the way to change what its rows show.
pub struct Menu {
    api: Api,
    provider: u64,
    root: Page,
    listener: Listener,
}

struct Row0 {
    listener: Listener,
    number: usize,
}

fn error(what: &str, code: u32) -> String {
    format!("ERNativeUI: {what} failed with {code}")
}

macro_rules! function {
    ($menu:expr, $name:ident) => {
        $menu.api.$name.ok_or(concat!("ERNativeUI has no ", stringify!($name)))?
    };
}

unsafe extern "C" fn pressed(data: *mut c_void) {
    tell(data, Changed::Pressed);
}

unsafe extern "C" fn position(data: *mut c_void, value: u8) {
    tell(data, Changed::Position(value as usize));
}

unsafe extern "C" fn answered(data: *mut c_void, result: u32, response: u32) {
    const FIRST_BUTTON: u32 = 1;
    tell(data, Changed::Answer(result == 0 && response == FIRST_BUTTON));
    // SAFETY: made in `Menu::ask` for this one question, which is over now.
    drop(unsafe { Box::from_raw(data.cast::<Row0>()) });
}

unsafe extern "C" fn slid(data: *mut c_void, context: *const c_void) {
    // SAFETY: a slider's callback gets this structure.
    tell(data, Changed::Position(unsafe { (*context.cast::<SliderContext>()).index } as usize));
}

unsafe extern "C" fn typed(data: *mut c_void, context: *const c_void) {
    // SAFETY: a text field's callback gets this structure, valid during the call.
    let text = unsafe {
        let view = (*context.cast::<TextContext>()).value;
        if view.length == 0 { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(view.data, view.length as usize)) }
    };
    tell(data, Changed::Text(text));
}

unsafe extern "C" fn coloured(data: *mut c_void, context: *const c_void) {
    // SAFETY: a colour picker's callback gets this structure.
    let [r, g, b, _] = unsafe { (*context.cast::<ColorContext>()).value };
    tell(data, Changed::Color([r, g, b]));
}

fn tell(data: *mut c_void, change: Changed) {
    // SAFETY: made in `Menu::context`; a row's is never freed, a question's only after this.
    let row = unsafe { &*data.cast::<Row0>() };
    // A panic must not reach the caller, which isn't Rust.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (row.listener)(row.number, change)));
}

/// Connects and starts a menu. ERNativeUI accepts new menus only in the first seconds after the start of the game.
pub fn connect(module: usize, listener: Listener) -> Result<Menu, String> {
    let start = Instant::now();
    let get_api = loop {
        // SAFETY: valid names.
        let found = unsafe { GetModuleHandleW(w!("ERNativeUI.dll")).ok().and_then(|m| GetProcAddress(m, s!("ERUI_GetApi"))) };
        match found {
            Some(f) => break f,
            None if start.elapsed() > Duration::from_secs(10) => {
                return Err("ERNativeUI.dll isn't loaded; the Mod Options tab needs it".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // SAFETY: the export has this signature.
    let get_api: unsafe extern "C" fn(u32, *mut Api) -> u32 = unsafe { std::mem::transmute(get_api) };
    let api = loop {
        // SAFETY: all fields are numbers or optional functions, for which zero is a valid value.
        let mut api: Api = unsafe { std::mem::zeroed() };
        api.size = size_of::<Api>() as u32;
        match unsafe { get_api(VERSION, &mut api) } {
            0 => break api,
            NOT_READY if start.elapsed() < Duration::from_secs(30) => std::thread::sleep(Duration::from_millis(20)),
            code => return Err(error("the connection", code)),
        }
    };
    let mut menu = Menu { api, provider: 0, root: 0, listener };
    let name = Wide::new("Mod Options");
    let desc = ProviderDesc {
        size: size_of::<ProviderDesc>() as u32,
        api_version: menu.api.api_version,
        flags: 0,
        root_priority: 1000,
        owner_module: module as *mut c_void,
        provider_id: id("erpf"),
        display_name: name.view(),
    };
    // SAFETY: a valid description; everything in it is copied.
    let code = unsafe { function!(menu, register_provider)(&desc, &mut menu.provider, &mut menu.root) };
    if code == 0 { Ok(menu) } else { Err(error("the registration", code)) }
}

fn id(text: &'static str) -> Id {
    Id { data: text.as_ptr(), length: text.len() as u32, reserved: 0 }
}

fn done(what: &str, code: u32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(error(what, code)) }
}

impl Menu {
    /// The first page of the game's options, where every mod's row goes. Not a tab of its own: ERNativeUI 1.3.0 can only
    /// add one to the title screen's eight tabs. In the world there is a ninth, Quit Game, and then an added tab doesn't
    /// show up and leaves the game's Graphics page empty.
    pub fn root(&self) -> Page {
        self.root
    }

    fn context(&self, number: usize) -> *mut c_void {
        Box::into_raw(Box::new(Row0 { listener: self.listener, number })).cast()
    }

    pub fn page(&self, parent: Page, label: &str, help: &str) -> Result<Page, String> {
        let (label, help) = (Wide::new(label), Wide::new(help));
        let desc = SubmenuDesc {
            size: size_of::<SubmenuDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            page_title: label.view(),
            page_help: help.view(),
            enabled: 1,
            reserved: 0,
        };
        let (mut page, mut row) = (0, 0);
        // SAFETY: as above.
        done("a page", unsafe { function!(self, add_submenu)(self.provider, parent, &desc, &mut page, &mut row) })?;
        Ok(page)
    }

    /// A button; without a number one that can't be pressed.
    pub fn button(&self, page: Page, label: &str, help: &str, number: Option<usize>) -> Result<Row, String> {
        let (label, help) = (Wide::new(label), Wide::new(help));
        let desc = ButtonDesc {
            size: size_of::<ButtonDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            callback: Some(pressed),
            user_data: self.context(number.unwrap_or(usize::MAX)),
            enabled: number.is_some().into(),
            reserved: 0,
        };
        let mut row = 0;
        // SAFETY: as above.
        done("a button", unsafe { function!(self, add_button)(self.provider, page, &desc, &mut row) })?;
        Ok(row)
    }

    pub fn toggle(&self, page: Page, label: &str, help: &str, on: bool, number: usize) -> Result<Row, String> {
        let (label, help) = (Wide::new(label), Wide::new(help));
        let desc = ToggleDesc {
            size: size_of::<ToggleDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            callback: Some(position),
            user_data: self.context(number),
            initial_value: on.into(),
            reserved8: [0; 3],
            enabled: 1,
        };
        let mut row = 0;
        // SAFETY: as above.
        done("a switch", unsafe { function!(self, add_toggle)(self.provider, page, &desc, &mut row) })?;
        Ok(row)
    }

    /// Up to `IN_ROW` choices are switched in the row itself, with left and right; more of them are a list that opens.
    pub fn choice(&self, page: Page, label: &str, help: &str, items: &[&str], now: usize, number: usize) -> Result<Row, String> {
        self.list(page, label, help, items, now, number, items.len() <= IN_ROW)
    }

    /// Choices that are always switched in the row itself, with left and right.
    pub fn selector(&self, page: Page, label: &str, help: &str, items: &[&str], now: usize, number: usize) -> Result<Row, String> {
        self.list(page, label, help, items, now, number, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn list(&self, page: Page, label: &str, help: &str, items: &[&str], now: usize, number: usize, in_row: bool) -> Result<Row, String> {
        let (label, help) = (Wide::new(label), Wide::new(help));
        let items: Vec<Wide> = items.iter().map(|i| Wide::new(i)).collect();
        let views: Vec<Text> = items.iter().map(Wide::view).collect();
        let desc = ChoiceDesc {
            size: size_of::<ChoiceDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            callback: Some(position),
            user_data: self.context(number),
            options: views.as_ptr(),
            option_count: views.len() as u32,
            initial_index: now as u8,
            reserved8: [0; 3],
        };
        let add = if in_row { function!(self, add_inline_choice) } else { function!(self, add_popup_choice) };
        let mut row = 0;
        // SAFETY: as above.
        done("a list", unsafe { add(self.provider, page, &desc, &mut row) })?;
        Ok(row)
    }

    pub fn slider(&self, page: Page, label: &str, help: &str, items: &[&str], now: usize, number: usize) -> Result<Row, String> {
        let (label, help) = (Wide::new(label), Wide::new(help));
        let items: Vec<Wide> = items.iter().map(|i| Wide::new(i)).collect();
        let views: Vec<Text> = items.iter().map(Wide::view).collect();
        let desc = SliderDesc {
            size: size_of::<SliderDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            callback: Some(slid),
            user_data: self.context(number),
            values: views.as_ptr(),
            value_count: views.len() as u32,
            initial_index: now as u32,
            enabled: 1,
            reserved: 0,
        };
        let mut row = 0;
        // SAFETY: as above.
        done("a slider", unsafe { function!(self, add_custom_slider)(self.provider, page, &desc, &mut row) })?;
        Ok(row)
    }

    pub fn text(&self, page: Page, label: &str, help: &str, value: &str, longest: usize, number: usize) -> Result<Row, String> {
        let (label, help, value, empty) = (Wide::new(label), Wide::new(help), Wide::new(value), Wide::new("(empty)"));
        let desc = TextInputDesc {
            size: size_of::<TextInputDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            initial_value: value.view(),
            placeholder: empty.view(),
            callback: Some(typed),
            user_data: self.context(number),
            maximum_length: longest as u32,
            reserved: 0,
        };
        let mut row = 0;
        // SAFETY: as above.
        done("a text field", unsafe { function!(self, add_text_input)(self.provider, page, &desc, &mut row) })?;
        Ok(row)
    }

    pub fn color(&self, page: Page, label: &str, help: &str, [r, g, b]: [u8; 3], number: usize) -> Result<Row, String> {
        let (label, help) = (Wide::new(label), Wide::new(help));
        let desc = ColorDesc {
            size: size_of::<ColorDesc>() as u32,
            flags: 0,
            label: label.view(),
            help: help.view(),
            callback: Some(coloured),
            user_data: self.context(number),
            initial_value: [r, g, b, 0],
            enabled: 1,
        };
        let mut row = 0;
        // SAFETY: as above.
        done("a colour", unsafe { function!(self, add_color_picker)(self.provider, page, &desc, &mut row) })?;
        Ok(row)
    }

    /// Hands the finished menu to the game. Returns when it is there.
    pub fn show(&self) -> Result<(), String> {
        // SAFETY: a valid provider.
        done("showing the menu", unsafe { function!(self, commit_provider)(self.provider) })
    }

    pub fn give_up(&self) {
        if let Some(abort) = self.api.abort_provider {
            // SAFETY: a valid provider.
            unsafe { abort(self.provider) };
        }
    }

    /// Asks the player a question with Yes and No in the game's own window. The answer comes later, as `Changed::Answer` for
    /// this number. False if the question can't be asked.
    pub fn ask(&self, question: &str, number: usize) -> bool {
        const YES_NO: u32 = 5;
        const CENTER: u32 = 1;
        let Some(enqueue) = self.api.enqueue_alert else { return false };
        let text = Wide::new(question);
        let data = self.context(number);
        let desc = AlertDesc {
            size: size_of::<AlertDesc>() as u32,
            flags: 0,
            message: text.view(),
            callback: Some(answered),
            user_data: data,
            buttons: YES_NO,
            placement: CENTER,
        };
        // SAFETY: a valid provider and description; the text is copied before the call returns.
        let queued = unsafe { enqueue(self.provider, &desc) } == 0;
        if !queued {
            // SAFETY: nobody else has it: the question wasn't taken.
            drop(unsafe { Box::from_raw(data.cast::<Row0>()) });
        }
        queued
    }

    pub fn set_position(&self, row: Row, slider: bool, position: usize) {
        // SAFETY: a valid provider and row; a wrong one is only refused.
        unsafe {
            match (slider, self.api.set_custom_slider_index, self.api.set_row_value) {
                (true, Some(set), _) => set(self.provider, row, position as u32),
                (false, _, Some(set)) => set(self.provider, row, position as u8),
                _ => 0,
            };
        }
    }

    pub fn set_text(&self, row: Row, text: &str) {
        let text = Wide::new(text);
        if let Some(set) = self.api.set_text_input_value {
            // SAFETY: as above.
            unsafe { set(self.provider, row, &text.view()) };
        }
    }

    pub fn set_color(&self, row: Row, [r, g, b]: [u8; 3]) {
        if let Some(set) = self.api.set_color_picker_value {
            // SAFETY: as above.
            unsafe { set(self.provider, row, &[r, g, b, 0]) };
        }
    }
}
