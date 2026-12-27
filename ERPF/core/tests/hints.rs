//! What comments say about an option.
use erpf_core::{Control, Doc, Format, Row, Schema, Value, page};

fn control(text: &str) -> Control {
    let doc = Doc::parse(text, Format::Ini).unwrap();
    let mut page = page::build("Mod", "", &doc, &Schema::default());
    match page.rows.pop().unwrap() {
        Row::Option { control, .. } => control,
        other => panic!("{other:?}"),
    }
}

fn labels(control: &Control) -> Vec<&str> {
    match control {
        Control::Choice(items) | Control::Slider(items) => items.iter().map(|i| &*i.0).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn switches() {
    let on_off = Control::Switch(Value::Int(0), Value::Int(1));
    for text in [
        "# Hide it (1 = yes)\nhide=0",
        "# Set this to 0 to switch the mod off without deleting it.\nenabled = 1",
        "# Off by default.\nwheel_adjust = 0",
        "skip_intro_logos = 1",
        "# Quality: 0 = off, 1 = on\nq=1",
    ] {
        assert_eq!(control(text), on_off, "{text}");
    }
    assert!(matches!(control("# Number of visible slots kept.\nMargin = 1"), Control::Slider(_)));
    assert_eq!(control("Fancy = Yes"), Control::Switch(Value::Str("No".into()), Value::Str("Yes".into())));
}

#[test]
fn lists() {
    let depth = control("#   1 = 4 MB     2 = 16 MB     3 = 32 MB\n#\n# Leave at 3. Lower is cheaper.\nsearch_depth = 3");
    assert_eq!(labels(&depth), ["4 MB", "16 MB", "32 MB"]);
    assert_eq!(labels(&control("# auto (Windows language), en, ru. Others are ignored.\nlanguage=auto")), ["Auto", "En", "Ru"]);
    assert_eq!(labels(&control("# Can be either 'linear' or 'curve'.\nmode=curve")), ["Linear", "Curve"]);
    assert_eq!(labels(&control("# \"off\", \"manual\" (uses Color) or \"dynamic\".\nmode=off")), ["Off", "Manual", "Dynamic"]);
    assert_eq!(labels(&control("# Where:\n# \"ui\" - before the HUD, or not\n# \"present\" - at the end\nat=ui")), ["UI", "Present"]);
    assert_eq!(labels(&control("# F1..F12 or none\nkey=F9")).len(), 13);
}

#[test]
fn sliders() {
    let pos = control("# A fraction of the screen (0..1).\npos=0.02");
    assert_eq!((labels(&pos)[0], labels(&pos).last().copied(), labels(&pos).len()), ("0.00", Some("1.00"), 101));
    let blink = control("# Seconds before the end (0 = off)\nblink_seconds=10");
    assert_eq!(labels(&blink)[0], "0 (off)");
    let slots = control("# It accepts 8 through 10.\nslots = 8");
    assert_eq!(labels(&slots), ["8", "9", "10"]);
    // The value from the file is always one of the positions.
    assert!(labels(&control("drop_percent = 8.350000")).contains(&"8.35"));
    assert!(labels(&control("limit = 144")).contains(&"144"));
}

#[test]
fn text_and_what_does_not_fit() {
    assert_eq!(control("name = hello"), Control::Text);
    assert_eq!(control("ids = 628, 4600, 4602, 501236, 501237, 501238"), Control::Fixed);
}

#[test]
fn banners_are_sections() {
    let text = "# Mod\n\nenabled = 1\n\n# ======\n# HOW FAR BACK\n#\n# For each group.\n# ======\n\n# Larger than you.\nbulky_a = 1.3\nbulky_b = 12.0\nlarge_a = 1.5\n\n; ===== HP =====\n\nx = 5\n";
    let doc = Doc::parse(text, Format::Ini).unwrap();
    let groups: Vec<_> = doc.entries.iter().map(|e| e.group.as_str()).collect();
    assert_eq!(groups, ["", "How far back", "How far back", "How far back", "HP"]);
    let page = page::build("Mod", "", &doc, &Schema::default());
    let helps: Vec<_> = page.rows.iter().map(|r| match r { Row::Option { help, .. } => help.as_str(), Row::Page(p) => &p.title }).collect();
    assert_eq!(helps, ["", "Larger than you.", "Larger than you.", "", ""]);
}

#[test]
fn repeated_keys_name_their_section() {
    let doc = Doc::parse("[Items]\nEnabled = true\nRange = 2.0\n[Chests]\nEnabled = true\nRange = 2.0\n", Format::Toml).unwrap();
    let page = page::build("Mod", "", &doc, &Schema::default());
    let names: Vec<_> = page.rows.iter().map(|r| match r { Row::Option { label, .. } => label.as_str(), Row::Page(p) => &p.title }).collect();
    assert_eq!(names, ["Items: Enabled", "Items: Range", "Chests: Enabled", "Chests: Range"]);
}

#[test]
fn help_fits_the_line() {
    let note = "Needs a restart.";
    assert_eq!(page::fit("", note), note);
    assert_eq!(page::fit("Hide the panel", note), "Hide the panel. Needs a restart.");
    let long = "Adjust the camera with the mouse wheel, while it is open for a large enemy. Off by default. Scroll towards you for more room.";
    assert_eq!(page::fit(long, note), "Adjust the camera with the mouse wheel, while it is open for a large enemy. Needs a restart.");
    let endless = "word ".repeat(60);
    let cut = page::fit(endless.trim(), note);
    assert!(cut.chars().count() <= 104 && cut.ends_with("word\u{2026} Needs a restart."), "{cut}");
}

#[test]
fn lists_that_count_up_can_be_sliders() {
    let items = |values: &[&str]| values.iter().map(|v| ((*v).to_owned(), Value::Str((*v).to_owned()))).collect::<Vec<_>>();
    assert!(erpf_core::hint::counts_up(&items(&["game", "display", "40", "50", "72", "144"])));
    assert!(erpf_core::hint::counts_up(&[("Low".to_owned(), Value::Int(1)), ("High".to_owned(), Value::Float(2.5))]));
    // Names in between, numbers that fall, and names only are lists.
    assert!(!erpf_core::hint::counts_up(&items(&["40", "display", "72"])));
    assert!(!erpf_core::hint::counts_up(&items(&["72", "50"])));
    assert!(!erpf_core::hint::counts_up(&items(&["F1", "F2", "F3"])));
    assert!(!erpf_core::hint::counts_up(&items(&["a", "b", "c", "1", "2"])));
}

#[test]
fn values_are_the_same_setting() {
    use erpf_core::hint::same;
    assert!(same(&Value::Float(1.3), &Value::Float(1.0 + 3.0 * 0.1)));
    assert!(same(&Value::Int(2), &Value::Float(2.0)));
    assert!(same(&Value::Str("FSR4".into()), &Value::Str("fsr4".into())));
    assert!(!same(&Value::Float(1.5), &Value::Float(1.25)));
    assert!(!same(&Value::Bool(true), &Value::Bool(false)));
    assert!(!same(&Value::Str("auto".into()), &Value::Str("game".into())));
}

