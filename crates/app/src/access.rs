//! What screen readers see: a window with fields, buttons and the list, made from the same places that
//! can be clicked. The selected row counts as focused, so walking through the list reads it out.
#![allow(non_upper_case_globals)] // The constants of UI Automation are matched on under their own names.
use crate::state::State;
use crate::view::{Act, Role, Scene, Zone};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, MutexGuard};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Id {
    Root,
    List,
    Item(Zone, Act),
}

struct Node {
    id: Id,
    name: String,
    role: Role,
    on: Option<bool>,
    /// Screen pixels.
    r: UiaRect,
    value: String,
    /// The how manieth of how many.
    of: Option<(i32, i32)>,
}

struct Table {
    window: isize,
    nodes: Vec<Node>,
    list: UiaRect,
    list_name: &'static str,
    focus: Option<Id>,
}

/// What is on screen at the moment. Asked from whatever thread the screen reader's request arrives on.
static TABLE: Mutex<Table> = Mutex::new(Table { window: 0, nodes: vec![], list: UiaRect { left: 0.0, top: 0.0, width: 0.0, height: 0.0 }, list_name: "", focus: None });

fn table() -> MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `origin` is where the main view begins, in screen pixels.
pub fn publish(window: HWND, s: &State, scene: &Scene, origin: (f32, f32), k: f32) {
    let screen = |r: smooth_shapes::Rect| UiaRect { left: (origin.0 + r.x * k) as f64, top: (origin.1 + r.y * k) as f64, width: (r.w * k) as f64, height: (r.h * k) as f64 };
    let mut nodes = vec![];
    let mut zones = s.zones(scene);
    // Reading order is the other way round than what lies on top of what.
    zones.reverse();
    for (zone, (ox, oy), _) in zones {
        for (spot, r) in scene.spots(zone) {
            let of = match spot.act {
                Act::Row(id) if zone == Zone::List => s.position(id).map(|i| (i as i32 + 1, s.list.len() as i32)),
                Act::Glyph(n) => s.panel().map(|p| (n as i32 + 1, p.grid.cells.len() as i32)),
                _ => None,
            };
            let value = match spot.act {
                Act::Field => s.query.text().to_string(),
                Act::ProgramField => s.program.text().to_string(),
                _ => String::new(),
            };
            let on = if of.is_some() && s.panel().is_none() { Some(s.chosen_item().is_some_and(|i| spot.act == Act::Row(i.id))) } else { spot.on };
            nodes.push(Node { id: Id::Item(zone, spot.act), name: spot.name.to_string(), role: spot.role, on, r: screen(r.offset(ox, oy)), value, of });
        }
    }
    let find = |act: Act| nodes.iter().find(|n| matches!(n.id, Id::Item(_, a) if a == act)).map(|n| n.id);
    let cell = s.panel().map(|p| s.tones.as_ref().map_or(Act::Glyph(p.chosen as u32), |t| Act::Tone(t.chosen)));
    let chosen = cell.or(s.chosen_item().map(|i| Act::Row(i.id))).filter(|_| s.page == crate::state::Page::Main);
    let focus = s.focus.and_then(find).or(chosen.and_then(find)).or(find(Act::Field));
    let old = {
        let mut t = table();
        (t.window, t.nodes, t.list, t.list_name) = (window.0 as isize, nodes, screen(scene.list_port.r), s.board.set().map_or(s.theme.s.history, |_| s.theme.s.boards[s.board as usize]));
        std::mem::replace(&mut t.focus, focus)
    };
    if let Some(id) = focus.filter(|_| old != focus) {
        // SAFETY: plain calls; the provider is counted.
        unsafe {
            if UiaClientsAreListening().as_bool() {
                let _ = UiaRaiseAutomationEvent(&simple(id), UIA_AutomationFocusChangedEventId);
            }
        }
    }
}
/// Nothing is on screen any more.
pub fn withdraw() {
    let mut t = table();
    t.nodes.clear();
    t.focus = None;
}

/// The answer to `WM_GETOBJECT`.
pub fn answer(h: HWND, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    if l.0 as i32 != UiaRootObjectId {
        return None;
    }
    // The answer asks back at once, so the table must be free again.
    let ours = table().window == h.0 as isize;
    // SAFETY: called for the message the arguments came with.
    ours.then(|| unsafe { UiaReturnRawElementProvider(h, w, l, &simple(Id::Root)) })
}

fn simple(id: Id) -> IRawElementProviderSimple {
    if id == Id::Root { Root.into() } else { Element(id).into() }
}
fn fragment(id: Id) -> IRawElementProviderFragment {
    if id == Id::Root { Root.into() } else { Element(id).into() }
}
/// Success, but there is none.
fn nothing<T>() -> Result<T> {
    Err(Error::empty())
}
fn gone() -> Error {
    HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32).into()
}
fn in_list(id: &Id) -> bool {
    matches!(id, Id::Item(Zone::List, _))
}
/// The children of an element, in reading order.
fn children(t: &Table, of: Id) -> Vec<Id> {
    let all = t.nodes.iter().map(|n| n.id);
    match of {
        Id::List => all.filter(in_list).collect(),
        Id::Item(..) => vec![],
        Id::Root => {
            let mut out: Vec<Id> = all.map(|id| if in_list(&id) { Id::List } else { id }).collect();
            let mut seen = false;
            out.retain(|id| *id != Id::List || !std::mem::replace(&mut seen, true));
            out
        }
    }
}
fn parent(id: Id) -> Option<Id> {
    match id {
        Id::Root => None,
        id if in_list(&id) => Some(Id::List),
        _ => Some(Id::Root),
    }
}
fn navigate(id: Id, d: NavigateDirection) -> Result<IRawElementProviderFragment> {
    let t = table();
    let beside = |by: isize| {
        let all = children(&t, parent(id)?);
        let i = all.iter().position(|x| *x == id)?;
        all.get(i.checked_add_signed(by)?).copied()
    };
    let to = match d {
        NavigateDirection_Parent => parent(id),
        NavigateDirection_FirstChild => children(&t, id).first().copied(),
        NavigateDirection_LastChild => children(&t, id).last().copied(),
        NavigateDirection_NextSibling => beside(1),
        NavigateDirection_PreviousSibling => beside(-1),
        _ => None,
    };
    to.map_or_else(nothing, |id| Ok(fragment(id)))
}
fn of_node<T>(id: Id, f: impl FnOnce(&Node) -> T) -> Result<T> {
    table().nodes.iter().find(|n| n.id == id).map(f).ok_or_else(gone)
}
fn invoke(id: Id) -> Result<()> {
    if let Id::Item(_, act) = id {
        crate::win::invoke(act);
    }
    Ok(())
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot)]
struct Root;

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        nothing()
    }
    fn GetPropertyValue(&self, p: UIA_PROPERTY_ID) -> Result<VARIANT> {
        match p {
            UIA_NamePropertyId => Ok("Klippy".into()),
            UIA_ControlTypePropertyId => Ok(UIA_WindowControlTypeId.0.into()),
            _ => nothing(),
        }
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        let window = table().window;
        // SAFETY: fails for a window that is gone.
        unsafe { UiaHostProviderFromHwnd(HWND(window as _)) }
    }
}
impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, d: NavigateDirection) -> Result<IRawElementProviderFragment> {
        navigate(Id::Root, d)
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        nothing()
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        // Windows knows where its windows are.
        Ok(UiaRect::default())
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        nothing()
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root.into())
    }
}
impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let inside = |r: &UiaRect| x >= r.left && y >= r.top && x < r.left + r.width && y < r.top + r.height;
        let id = table().nodes.iter().rev().find(|n| inside(&n.r)).map_or(Id::Root, |n| n.id);
        Ok(fragment(id))
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let id = table().focus;
        id.map_or_else(nothing, |id| Ok(fragment(id)))
    }
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IInvokeProvider, IToggleProvider, ISelectionItemProvider, IValueProvider)]
struct Element(Id);

impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }
    fn GetPatternProvider(&self, p: UIA_PATTERN_ID) -> Result<IUnknown> {
        if self.0 == Id::List {
            return nothing();
        }
        let role = of_node(self.0, |n| n.role)?;
        let fits = match p {
            UIA_InvokePatternId => role != Role::Field && role != Role::Switch,
            UIA_TogglePatternId => role == Role::Switch,
            UIA_SelectionItemPatternId => matches!(role, Role::Row | Role::Tab | Role::Choice),
            UIA_ValuePatternId => role == Role::Field,
            _ => false,
        };
        if fits { Ok(self.to_interface()) } else { nothing() }
    }
    fn GetPropertyValue(&self, p: UIA_PROPERTY_ID) -> Result<VARIANT> {
        if self.0 == Id::List {
            return match p {
                UIA_ControlTypePropertyId => Ok(UIA_ListControlTypeId.0.into()),
                UIA_NamePropertyId => Ok(table().list_name.into()),
                _ => nothing(),
            };
        }
        let focused = table().focus == Some(self.0);
        of_node(self.0, |n| {
            Some(match p {
                UIA_NamePropertyId => n.name.as_str().into(),
                UIA_ControlTypePropertyId => {
                    let kind = match n.role {
                        Role::Button => UIA_ButtonControlTypeId,
                        Role::Tab => UIA_TabItemControlTypeId,
                        Role::Row => UIA_ListItemControlTypeId,
                        Role::Field => UIA_EditControlTypeId,
                        Role::Switch => UIA_CheckBoxControlTypeId,
                        Role::Choice => UIA_RadioButtonControlTypeId,
                    };
                    kind.0.into()
                }
                UIA_IsKeyboardFocusablePropertyId | UIA_IsEnabledPropertyId => true.into(),
                UIA_HasKeyboardFocusPropertyId => focused.into(),
                UIA_PositionInSetPropertyId => n.of?.0.into(),
                UIA_SizeOfSetPropertyId => n.of?.1.into(),
                _ => return None,
            })
        })?
        .map_or_else(nothing, Ok)
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        nothing()
    }
}
impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, d: NavigateDirection) -> Result<IRawElementProviderFragment> {
        navigate(self.0, d)
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        let mut h = DefaultHasher::new();
        self.0.hash(&mut h);
        let h = h.finish();
        // SAFETY: three numbers go into an array made for three numbers.
        unsafe {
            let a = SafeArrayCreateVector(VT_I4, 0, 3);
            for (i, v) in [UiaAppendRuntimeId as i32, h as i32, (h >> 32) as i32].iter().enumerate() {
                SafeArrayPutElement(a, &(i as i32), v as *const i32 as _)?;
            }
            Ok(a)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        if self.0 == Id::List {
            return Ok(table().list);
        }
        of_node(self.0, |n| n.r)
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        nothing()
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root.into())
    }
}
impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        invoke(self.0)
    }
}
impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        invoke(self.0)
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        of_node(self.0, |n| if n.on == Some(true) { ToggleState_On } else { ToggleState_Off })
    }
}
impl ISelectionItemProvider_Impl for Element_Impl {
    fn Select(&self) -> Result<()> {
        // Choosing a row pastes it, which is more than selecting it.
        if in_list(&self.0) { Ok(()) } else { invoke(self.0) }
    }
    fn AddToSelection(&self) -> Result<()> {
        self.Select()
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        Ok(())
    }
    fn IsSelected(&self) -> Result<BOOL> {
        of_node(self.0, |n| (n.on == Some(true)).into())
    }
    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        if in_list(&self.0) { Ok(simple(Id::List)) } else { nothing() }
    }
}
impl IValueProvider_Impl for Element_Impl {
    fn SetValue(&self, _: &PCWSTR) -> Result<()> {
        Err(E_ACCESSDENIED.into())
    }
    fn Value(&self) -> Result<BSTR> {
        of_node(self.0, |n| n.value.as_str().into())
    }
    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok(true.into())
    }
}
