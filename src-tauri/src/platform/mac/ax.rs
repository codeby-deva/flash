//! What macOS's Accessibility says about an app's windows: the names of its
//! buttons, a direct way to press them, and where its secrets are. Port of
//! `app/controls/mac.js`. Everything read here stays on this Mac, except what
//! `page` finds, unless someone turned off “Share button names”.

use super::Point;
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFGetTypeID, CFRange, CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use flash_core::controls::{self, Control, Rect};
use flash_core::page::{Found, Page, Web};
use flash_core::secrets::{self, Why};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyMultipleAttributeValues(
        element: CFTypeRef,
        attributes: CFArrayRef,
        options: u32,
        values: *mut CFArrayRef,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyElementAtPosition(
        element: CFTypeRef,
        x: f32,
        y: f32,
        found: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyActionNames(element: CFTypeRef, names: *mut CFArrayRef) -> i32;
    fn AXUIElementPerformAction(element: CFTypeRef, action: CFStringRef) -> i32;
    fn AXUIElementSetAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> i32;
    fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
    fn AXUIElementGetTypeID() -> usize;
    fn AXValueGetTypeID() -> usize;
    fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
}

const POINT: u32 = 1;
const SIZE: u32 = 2;
const RECT: u32 = 3;
const RANGE: u32 = 4;

/// Refused before anything happened, so nothing was pressed.
const INVALID_ELEMENT: i32 = -25202;
const ACTION_UNSUPPORTED: i32 = -25206;

/// No single answer from another app may take longer.
const ANSWER: f32 = 0.12;
/// Pressing can open a dialog, and then the app answers late.
const PRESS_ANSWER: f32 = 0.6;

/// One control or window in another app.
#[derive(Clone)]
pub struct Element(CFType);

// SAFETY: a CFType is reference counted atomically, and the Accessibility
// functions used here send a message to the other app from any thread.
unsafe impl Send for Element {}
unsafe impl Sync for Element {}

impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Element {
    /// `value` must follow the create rule.
    fn own(value: CFTypeRef) -> Option<CFType> {
        // SAFETY: only called with what a Copy or Create function returned.
        (!value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) })
    }

    fn from(value: CFType) -> Option<Element> {
        // SAFETY: reading the type of a live object.
        let kind = unsafe { CFGetTypeID(value.as_CFTypeRef()) };
        (kind == unsafe { AXUIElementGetTypeID() }).then(|| {
            // SAFETY: just checked that it is an element.
            unsafe { AXUIElementSetMessagingTimeout(value.as_CFTypeRef(), ANSWER) };
            Element(value)
        })
    }

    pub fn app(pid: i32) -> Option<Element> {
        // SAFETY: creates an object; the app doesn't have to exist.
        Element::own(unsafe { AXUIElementCreateApplication(pid) }).and_then(Element::from)
    }

    fn raw(&self) -> CFTypeRef {
        self.0.as_CFTypeRef()
    }

    fn get(&self, name: &str) -> Option<CFType> {
        let name = CFString::new(name);
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: both objects are alive, and `out` is only read on success.
        let error = unsafe {
            AXUIElementCopyAttributeValue(self.raw(), name.as_concrete_TypeRef(), &mut out)
        };
        if error == 0 {
            Element::own(out)
        } else {
            None
        }
    }

    fn element(&self, name: &str) -> Option<Element> {
        Element::from(self.get(name)?)
    }

    /// Several attributes with one message. Missing ones are `None`.
    fn many(&self, names: &CFArray<CFString>, count: usize) -> Vec<Option<CFType>> {
        let mut out: CFArrayRef = std::ptr::null();
        // SAFETY: `names` outlives the call, and `out` is only read on success.
        let error = unsafe {
            AXUIElementCopyMultipleAttributeValues(
                self.raw(),
                names.as_concrete_TypeRef(),
                0,
                &mut out,
            )
        };
        if error != 0 || out.is_null() {
            return vec![None; count];
        }
        // SAFETY: follows the create rule and holds CoreFoundation objects.
        let values: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(out) };
        let mut list: Vec<Option<CFType>> = values.iter().map(|v| Some(v.clone())).collect();
        list.resize(count, None);
        list
    }

    pub fn pid(&self) -> i32 {
        let mut pid = 0;
        // SAFETY: writes one integer.
        unsafe { AXUIElementGetPid(self.raw(), &mut pid) };
        pid
    }

    fn can_press(&self) -> bool {
        let mut out: CFArrayRef = std::ptr::null();
        // SAFETY: `out` is only read on success.
        if unsafe { AXUIElementCopyActionNames(self.raw(), &mut out) } != 0 || out.is_null() {
            return false;
        }
        // SAFETY: an array of strings under the create rule.
        let names: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(out) };
        let found = names.iter().any(|n| *n == "AXPress");
        found
    }

    /// Press it, as VoiceOver does. The pointer isn't needed.
    pub fn press(&self) -> Pressed {
        if !self.can_press() {
            return Pressed::No;
        }
        let action = CFString::new("AXPress");
        // SAFETY: the element and the name are alive for the call.
        let error = unsafe {
            AXUIElementSetMessagingTimeout(self.raw(), PRESS_ANSWER);
            let error = AXUIElementPerformAction(self.raw(), action.as_concrete_TypeRef());
            AXUIElementSetMessagingTimeout(self.raw(), ANSWER);
            error
        };
        match error {
            INVALID_ELEMENT => Pressed::Gone,
            ACTION_UNSUPPORTED => Pressed::No,
            // A late answer usually means it opened something. It may have
            // been pressed, so it's never pressed again.
            _ => Pressed::Sent,
        }
    }

    /// Bring it into the visible part of its window. Changes nothing else.
    pub fn scroll_to(&self) -> bool {
        let action = CFString::new("AXScrollToVisible");
        // SAFETY: the element and the name are alive for the call.
        unsafe { AXUIElementPerformAction(self.raw(), action.as_concrete_TypeRef()) == 0 }
    }

    /// Give a field the keyboard, inside its own app.
    pub fn focus(&self) -> bool {
        self.set("AXFocused", CFBoolean::true_value().as_CFType())
    }

    pub fn text(&self) -> Option<String> {
        words(&self.get("AXValue")?)
    }

    /// Put text into a field, all at once.
    pub fn set_text(&self, text: &str) -> bool {
        self.set("AXValue", CFString::new(text).as_CFType())
    }

    fn set(&self, name: &str, value: CFType) -> bool {
        let name = CFString::new(name);
        // SAFETY: all three objects are alive for the call.
        unsafe {
            AXUIElementSetAttributeValue(
                self.raw(),
                name.as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            ) == 0
        }
    }

    /// On or off, for a checkbox or a switch.
    pub fn state(&self) -> Option<i64> {
        number(&self.get("AXValue")?)
    }

    /// Where some of its text is on the screen.
    fn text_rect(&self, start: usize, length: usize) -> Option<Rect> {
        let range = CFRange::init(start as isize, length as isize);
        let name = CFString::new("AXBoundsForRange");
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: the range is copied, and `out` is only read on success.
        let value = unsafe {
            let parameter = Element::own(AXValueCreate(RANGE, (&range as *const CFRange).cast()))?;
            let error = AXUIElementCopyParameterizedAttributeValue(
                self.raw(),
                name.as_concrete_TypeRef(),
                parameter.as_CFTypeRef(),
                &mut out,
            );
            if error != 0 {
                return None;
            }
            Element::own(out)?
        };
        let rect: CGRect = unbox(&value, RECT)?;
        rect_of(rect.origin, rect.size)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pressed {
    Sent,
    /// It can't be pressed this way. Nothing happened.
    No,
    /// It isn't there any more. Nothing happened.
    Gone,
}

fn unbox<T: Copy + Default>(value: &CFType, kind: u32) -> Option<T> {
    // SAFETY: the type is checked first, and T matches the kind at each call.
    unsafe {
        if CFGetTypeID(value.as_CFTypeRef()) != AXValueGetTypeID() {
            return None;
        }
        let mut out = T::default();
        (AXValueGetValue(value.as_CFTypeRef(), kind, (&mut out as *mut T).cast()) != 0)
            .then_some(out)
    }
}

fn rect_of(at: CGPoint, size: CGSize) -> Option<Rect> {
    let all = [at.x, at.y, size.width, size.height];
    (all.iter().all(|v| v.is_finite()) && size.width > 0.0 && size.height > 0.0).then_some(Rect {
        x: at.x,
        y: at.y,
        w: size.width,
        h: size.height,
    })
}

fn words(value: &CFType) -> Option<String> {
    value.downcast::<CFString>().map(|text| text.to_string())
}

fn number(value: &CFType) -> Option<i64> {
    value
        .downcast::<CFNumber>()
        .and_then(|n| n.to_i64())
        .or_else(|| {
            value
                .downcast::<CFBoolean>()
                .map(|b| i64::from(bool::from(b)))
        })
}

fn list(value: Option<&CFType>) -> Vec<Element> {
    let Some(array) = value.and_then(|v| v.downcast::<CFArray>()) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|item| {
            // SAFETY: arrays from Accessibility hold CoreFoundation objects.
            Element::from(unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) })
        })
        .collect()
}

const NODE: [&str; 11] = [
    "AXRole",
    "AXSubrole",
    "AXPosition",
    "AXSize",
    "AXEnabled",
    "AXHidden",
    "AXTitle",
    "AXDescription",
    "AXPlaceholderValue",
    "AXSelected",
    "AXChildren",
];

fn node_names() -> CFArray<CFString> {
    let names: Vec<CFString> = NODE.iter().map(|n| CFString::new(n)).collect();
    CFArray::from_CFTypes(&names)
}

struct Node {
    role: String,
    subrole: String,
    rect: Option<Rect>,
    enabled: bool,
    hidden: bool,
    title: String,
    selected: bool,
    children: Vec<Element>,
}

impl Node {
    fn read(element: &Element, names: &CFArray<CFString>) -> Node {
        let v = element.many(names, NODE.len());
        let text = |i: usize| v[i].as_ref().and_then(words).unwrap_or_default();
        let flag = |i: usize| v[i].as_ref().and_then(number);
        let place = v[2].as_ref().and_then(|p| unbox::<CGPoint>(p, POINT));
        let size = v[3].as_ref().and_then(|s| unbox::<CGSize>(s, SIZE));
        let title = [6, 7, 8]
            .into_iter()
            .map(text)
            .find(|t| !t.trim().is_empty())
            .unwrap_or_default();
        Node {
            role: text(0),
            subrole: text(1),
            rect: place.zip(size).and_then(|(p, s)| rect_of(p, s)),
            enabled: flag(4) != Some(0),
            hidden: flag(5) == Some(1),
            title: controls::plain(&title),
            selected: flag(9) == Some(1),
            children: list(v[10].as_ref()),
        }
    }

    fn field(&self) -> bool {
        matches!(
            self.role.as_str(),
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
        )
    }

    fn secure(&self) -> bool {
        self.subrole == "AXSecureTextField" || (self.field() && secrets::private_field(&self.title))
    }

    fn control(&self, element: &Element, names: &CFArray<CFString>) -> Option<Control> {
        let role = controls::role(&self.role, &self.subrole)?;
        let rect = self.rect.filter(|r| r.w >= 3.0 && r.h >= 3.0)?;
        let mut name = self.title.clone();
        if name.is_empty() {
            name = controls::window_button(&self.subrole)
                .unwrap_or("")
                .to_string();
        }
        if name.is_empty() {
            name = inner_text(&self.children, names);
        }
        if name.is_empty() && role == "button" {
            // A pop-up button is known by what it shows.
            name = controls::plain(&element.text().unwrap_or_default());
        }
        Some(Control { role, name, rect })
    }
}

/// The words drawn inside a link or button that has no title of its own.
fn inner_text(children: &[Element], names: &CFArray<CFString>) -> String {
    let mut found = Vec::new();
    let mut queue: VecDeque<(Element, u8)> =
        children.iter().take(12).map(|c| (c.clone(), 0)).collect();
    while let Some((element, depth)) = queue.pop_front() {
        let node = Node::read(&element, names);
        if node.role == "AXStaticText" {
            found.push(element.text().unwrap_or(node.title));
        } else if !node.title.is_empty() {
            found.push(node.title);
        } else if depth < 2 {
            queue.extend(node.children.into_iter().take(12).map(|c| (c, depth + 1)));
        }
        if found.len() >= 6 {
            break;
        }
    }
    controls::plain(&found.join(" "))
}

/// A control and the way to press it.
#[derive(Clone)]
pub struct Item {
    pub control: Control,
    pub element: Element,
}

/// What one look through an app's windows found.
#[derive(Default)]
pub struct Scan {
    pub items: Vec<Item>,
    /// Password fields, card numbers and codes, and why they're covered.
    pub secrets: Vec<(Rect, Why)>,
    /// Ordinary text on the screen, only when asked for.
    pub texts: Vec<String>,
    /// Something in the app shows that it's still working.
    pub progress: bool,
    /// False when the app was too big or too slow to look through in time.
    pub complete: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    Controls,
    /// Text fields, by their name.
    Fields,
    Secrets,
    Texts,
}

/// Apps built with Electron and browsers built on Chromium describe their pages
/// only after someone asks. Electron starts two seconds after the last time it
/// was asked, so asking again and again would keep it waiting forever.
fn rouse(app: &Element) {
    static ASKED: Mutex<Option<HashMap<i32, Instant>>> = Mutex::new(None);
    const AGAIN: Duration = Duration::from_secs(10);
    let pid = app.pid();
    {
        let mut asked = ASKED.lock().unwrap();
        let asked = asked.get_or_insert_with(HashMap::new);
        if asked.get(&pid).is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        asked.retain(|_, at| at.elapsed() < AGAIN);
        asked.insert(pid, Instant::now());
    }
    // Chromium takes this question as the sign that someone reads the page.
    let _ = app.get("AXRole");
    if asleep(app) != Some(false) {
        app.set("AXManualAccessibility", CFBoolean::true_value().as_CFType());
    }
}

/// Only Electron answers this one.
fn asleep(app: &Element) -> Option<bool> {
    number(&app.get("AXManualAccessibility")?).map(|on| on == 0)
}

/// Ask an app early to describe its pages, so they're there when needed.
pub fn wake(pid: i32) {
    if let Some(app) = Element::app(pid) {
        rouse(&app);
    }
}

/// The window the person works in.
fn front_window(app: &Element) -> Option<Element> {
    app.element("AXFocusedWindow")
        .or_else(|| list(app.get("AXWindows").as_ref()).into_iter().next())
}

/// The part of the window that's on the screen.
fn shown(window: &Node, screen: Rect) -> Rect {
    let Some(w) = window.rect else { return screen };
    let (x, y) = (w.x.max(screen.x), w.y.max(screen.y));
    Rect {
        x,
        y,
        w: ((w.x + w.w).min(screen.x + screen.w) - x).max(0.0),
        h: ((w.y + w.h).min(screen.y + screen.h) - y).max(0.0),
    }
}

fn inside(rect: &Rect, area: &Rect) -> bool {
    let (x, y) = rect.center();
    area.contains(x, y)
}

/// What `walk` tells about one element.
struct Step<'a> {
    element: &'a Element,
    node: &'a Node,
    names: &'a CFArray<CFString>,
    /// The visible part of the window.
    area: Rect,
    /// Where it is in the tree, for the reading order.
    path: &'a [u16],
    /// It's in a web page.
    web: bool,
    /// It's in a control that has a name already.
    named: bool,
}

/// Go through the front window, wide before deep. `visit` says whether what's
/// inside is wanted too, and whether it has a name now. False when there was no
/// time for all of it.
fn walk(
    pid: i32,
    screen: Rect,
    time: Duration,
    mut visit: impl FnMut(Step) -> Option<bool>,
) -> bool {
    let until = Instant::now() + time;
    let Some(app) = Element::app(pid) else {
        return false;
    };
    rouse(&app);
    let names = node_names();
    let Some(window) = front_window(&app) else {
        return false;
    };
    let area = shown(&Node::read(&window, &names), screen);
    let mut queue = VecDeque::from([(window, Vec::<u16>::new(), false, false)]);
    let mut seen = 0;
    while let Some((element, path, web, named)) = queue.pop_front() {
        seen += 1;
        if seen > 6000 || Instant::now() >= until {
            return false;
        }
        let node = Node::read(&element, &names);
        if node.hidden {
            continue;
        }
        let web = web || node.role == "AXWebArea";
        let step = Step {
            element: &element,
            node: &node,
            names: &names,
            area,
            path: &path,
            web,
            named,
        };
        let Some(named) = visit(step) else { continue };
        for (i, child) in node.children.into_iter().enumerate() {
            let mut path = path.clone();
            path.push(i.min(usize::from(u16::MAX)) as u16);
            queue.push_back((child, path, web, named));
        }
    }
    true
}

/// What the front window says is in it, for the AI: controls by name, also
/// those outside the visible part, and the visible text. Never what's inside a
/// field, and nothing about password fields.
pub fn page(pid: i32, screen: Rect, time: Duration) -> Page {
    let mut found: Vec<(Vec<u16>, Found)> = Vec::new();
    let mut texts: Vec<(Vec<u16>, String)> = Vec::new();
    let complete = walk(pid, screen, time, |s| {
        let node = s.node;
        if node.secure() {
            return None;
        }
        if node.field() {
            if let Some(rect) = node.rect.filter(|_| !node.title.is_empty()) {
                found.push((
                    s.path.to_vec(),
                    Found {
                        control: Control {
                            role: "field",
                            name: node.title.clone(),
                            rect,
                        },
                        visible: inside(&rect, &s.area),
                        web: s.web,
                    },
                ));
            }
            // What somebody wrote in it stays here.
            return None;
        }
        if let Some(control) = node.control(s.element, s.names) {
            if control.name.is_empty() || !node.enabled {
                return Some(s.named);
            }
            found.push((
                s.path.to_vec(),
                Found {
                    visible: inside(&control.rect, &s.area),
                    control,
                    web: s.web,
                },
            ));
            return Some(true);
        }
        if !s.named && node.rect.is_some_and(|r| r.overlaps(&s.area)) {
            let text = match node.role.as_str() {
                "AXStaticText" => s.element.text().unwrap_or_else(|| node.title.clone()),
                "AXImage" => node.title.clone(),
                _ => String::new(),
            };
            if !text.trim().is_empty() {
                texts.push((s.path.to_vec(), text.chars().take(4000).collect()));
            }
        }
        Some(s.named)
    });
    found.sort_by(|a, b| a.0.cmp(&b.0));
    texts.sort_by(|a, b| a.0.cmp(&b.0));
    Page {
        found: found.into_iter().map(|(_, f)| f).collect(),
        texts: texts.into_iter().map(|(_, t)| t).collect(),
        complete,
    }
}

/// The controls of the front window outside its visible part. Empty when there
/// was no time to look at all of it: then nobody knows if a name is there once.
pub fn beyond(pid: i32, screen: Rect, time: Duration) -> Vec<Item> {
    let mut items = Vec::new();
    let complete = walk(pid, screen, time, |s| {
        if s.node.field() || s.node.secure() {
            return None;
        }
        if let Some(control) = s.node.control(s.element, s.names) {
            if s.node.enabled && !control.name.is_empty() && !inside(&control.rect, &s.area) {
                items.push(Item {
                    control,
                    element: s.element.clone(),
                });
            }
        }
        Some(false)
    });
    if complete {
        items
    } else {
        Vec::new()
    }
}

/// How the web page in the front window is doing, if there is one.
pub fn web(pid: i32, time: Duration) -> Web {
    let mut web = Web::default();
    let Some(app) = Element::app(pid) else {
        return web;
    };
    let everywhere = Rect {
        x: -50_000.0,
        y: -50_000.0,
        w: 100_000.0,
        h: 100_000.0,
    };
    let mut there = false;
    walk(pid, everywhere, time, |s| {
        if there {
            return None;
        }
        if s.node.role == "AXWebArea" {
            there = true;
            web.filled = !s.node.children.is_empty();
            web.loaded = s
                .element
                .get("AXLoaded")
                .as_ref()
                .and_then(number)
                .map(|on| on != 0);
            web.host = s
                .element
                .get("AXURL")
                .and_then(|url| url.downcast::<CFURL>())
                .and_then(|url| flash_core::page::host(&url.get_string().to_string()));
            return None;
        }
        Some(false)
    });
    web.asleep = !web.filled && asleep(&app) == Some(true);
    web
}

fn roots(app: &Element, want: Want) -> Vec<Element> {
    let mut roots = Vec::new();
    if want == Want::Controls {
        roots.extend(app.element("AXFocusedWindow"));
        roots.extend(app.element("AXMenuBar"));
    }
    if roots.len() < 2 {
        for window in list(app.get("AXWindows").as_ref()) {
            if !roots.contains(&window) {
                roots.push(window);
            }
        }
    }
    roots
}

/// Look through an app's windows, the ones inside `area`, for at most `time`.
pub fn scan(pid: i32, area: Rect, want: Want, time: Duration) -> Scan {
    let until = Instant::now() + time;
    let mut result = Scan::default();
    let Some(app) = Element::app(pid) else {
        return result;
    };
    rouse(&app);
    let names = node_names();
    // Wide before deep, so a slow corner of a page doesn't hide the rest.
    let mut queue: VecDeque<Element> = roots(&app, want).into();
    let mut seen = 0;
    while let Some(element) = queue.pop_front() {
        seen += 1;
        if seen > 6000 || Instant::now() >= until {
            return result;
        }
        let node = Node::read(&element, &names);
        if node.hidden || node.rect.is_some_and(|r| !r.overlaps(&area)) {
            continue;
        }
        if want == Want::Controls {
            if let Some(control) = node.control(&element, &names).filter(|_| node.enabled) {
                // A closed menu keeps its items, but they aren't on screen.
                let closed = node.role == "AXMenuBarItem" && !node.selected;
                if !control.name.is_empty() {
                    result.items.push(Item {
                        control,
                        element: element.clone(),
                    });
                }
                if closed {
                    continue;
                }
            }
        } else if want == Want::Fields {
            if let Some(rect) = node.rect.filter(|_| node.field() && node.enabled) {
                result.items.push(Item {
                    control: Control {
                        role: "field",
                        name: node.title.clone(),
                        rect,
                    },
                    element: element.clone(),
                });
            }
        } else if let Some(rect) = node.rect {
            if node.secure() {
                result.secrets.push((rect, Why::Password));
                continue;
            }
            if node.role == "AXStaticText" || node.field() {
                let text = element.text().unwrap_or_else(|| node.title.clone());
                if want == Want::Texts {
                    result.texts.push(text.chars().take(4000).collect());
                } else {
                    hide(&mut result.secrets, &element, rect, &text);
                }
            }
            if matches!(
                node.role.as_str(),
                "AXProgressIndicator" | "AXBusyIndicator"
            ) {
                result.progress = true;
            }
        }
        queue.extend(node.children);
    }
    result.complete = true;
    result
}

/// Cover a secret inside a text. If macOS can't say where it is, cover all of it.
fn hide(secrets: &mut Vec<(Rect, Why)>, element: &Element, rect: Rect, text: &str) {
    // Card numbers and codes are near the top of a long document or nowhere.
    let text: String = text.chars().take(20_000).collect();
    for range in secrets::find(&text) {
        let (start, length) = secrets::utf16(&text, &range);
        secrets.push((
            element.text_rect(start, length).unwrap_or(rect),
            Why::Number,
        ));
    }
}

/// The control at a place in one app, also when another window covers it. The
/// words or picture inside a button lead to the button.
pub fn at(pid: Option<i32>, place: Point) -> Option<Item> {
    let mut element = hit(pid, place)?;
    let names = node_names();
    for _ in 0..6 {
        let node = Node::read(&element, &names);
        if let Some(control) = node.control(&element, &names) {
            return Some(Item { control, element });
        }
        // A field or a whole window isn't inside a button.
        if node.field() || matches!(node.role.as_str(), "AXWindow" | "AXApplication") {
            return None;
        }
        element = element.element("AXParent")?;
    }
    None
}

/// It has the same name and is in the same place as when it was found.
pub fn still(item: &Item) -> bool {
    let names = node_names();
    let node = Node::read(&item.element, &names);
    let near = |a: f64, b: f64| (a - b).abs() <= 2.0;
    node.enabled
        && node.control(&item.element, &names).is_some_and(|now| {
            let (a, b) = (now.rect, item.control.rect);
            now.role == item.control.role
                && now.name == item.control.name
                && near(a.x, b.x)
                && near(a.y, b.y)
                && near(a.w, b.w)
                && near(a.h, b.h)
        })
}

fn hit(pid: Option<i32>, place: Point) -> Option<Element> {
    let from = match pid {
        Some(pid) => Element::app(pid)?.0,
        // The object for the whole screen keeps the standard time limit: a
        // change there would apply to all of Flash.
        None => Element::own(unsafe { AXUIElementCreateSystemWide() })?,
    };
    let mut out: CFTypeRef = std::ptr::null();
    // SAFETY: `out` is only read on success.
    let error = unsafe {
        AXUIElementCopyElementAtPosition(
            from.as_CFTypeRef(),
            place.x as f32,
            place.y as f32,
            &mut out,
        )
    };
    if error != 0 {
        return None;
    }
    Element::own(out).and_then(Element::from)
}

/// Which app a click at this place would reach.
pub fn owner_at(place: Point) -> Option<i32> {
    hit(None, place).map(|e| e.pid())
}

/// A text field at a place, with its name.
pub fn field_at(pid: Option<i32>, place: Point) -> Option<Field> {
    field(hit(pid, place)?)
}

/// The field that gets what's typed.
#[derive(Clone)]
pub struct Field {
    pub element: Element,
    pub name: String,
    pub secure: bool,
}

pub fn focused(pid: i32) -> Option<Field> {
    field(Element::app(pid)?.element("AXFocusedUIElement")?)
}

fn field(element: Element) -> Option<Field> {
    let node = Node::read(&element, &node_names());
    node.field().then(|| Field {
        secure: node.secure(),
        name: node.title,
        element,
    })
}
