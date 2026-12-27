//! 让读屏软件（讲述人、NVDA 等）认识这个窗口：手写一个最小的 IAccessible。
//! 窗口是一个列表，每个可操作区域是它的一个子项，编号从 1 开始。
use crate::win::{press, seen, window};
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{SysAllocString, POINT, RECT};
use windows_sys::Win32::UI::Accessibility::{AccessibleObjectFromWindow, LresultFromObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, OBJID_WINDOW};

type This = *mut c_void;
type Hr = i32;
type Bstr = *const u16;
const OK: Hr = 0;
const NONE: Hr = 1; // S_FALSE
const BAD: Hr = 0x80070057u32 as i32;
const NOT_IMPL: Hr = 0x80004001u32 as i32;
const NO_INTERFACE: Hr = 0x80004002u32 as i32;
const VT_I4: u16 = 3;

/// VARIANT；这里只用到整数。
#[repr(C)]
#[derive(Clone, Copy)]
struct Var {
    kind: u16,
    _pad: [u16; 3],
    value: i64,
    _more: usize,
}
fn int(v: i32) -> Var {
    Var { kind: VT_I4, _pad: [0; 3], value: v as i64, _more: 0 }
}
/// 0 是窗口本身，n 是第 n 个子项。
fn child(v: Var) -> usize {
    if v.kind == VT_I4 { v.value as i32 as usize } else { 0 }
}

const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_DISPATCH: GUID = GUID::from_u128(0x00020400_0000_0000_c000_000000000046);
const IID_ACCESSIBLE: GUID = GUID::from_u128(0x618736e0_3c3d_11cf_810c_00aa00389b71);
fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

unsafe extern "system" fn query(this: This, id: *const GUID, out: *mut This) -> Hr {
    let ok = [IID_UNKNOWN, IID_DISPATCH, IID_ACCESSIBLE].iter().any(|i| same(i, &*id));
    *out = if ok { this } else { null_mut() };
    if ok { OK } else { NO_INTERFACE }
}
/// 对象一直存在，不需要计数。
unsafe extern "system" fn count(_: This) -> u32 {
    1
}
// IDispatch 的四个方法，读屏软件不用
unsafe extern "system" fn type_count(_: This, n: *mut u32) -> Hr {
    *n = 0;
    OK
}
unsafe extern "system" fn type_info(_: This, _: u32, _: u32, _: *mut This) -> Hr {
    NOT_IMPL
}
unsafe extern "system" fn ids(_: This, _: This, _: This, _: u32, _: u32, _: This) -> Hr {
    NOT_IMPL
}
unsafe extern "system" fn invoke(_: This, _: i32, _: This, _: u32, _: u16, _: This, _: This, _: This, _: This) -> Hr {
    NOT_IMPL
}

unsafe extern "system" fn parent(_: This, out: *mut This) -> Hr {
    AccessibleObjectFromWindow(window(), OBJID_WINDOW as u32, &IID_ACCESSIBLE, out)
}
unsafe extern "system" fn children(_: This, n: *mut i32) -> Hr {
    *n = seen().len() as i32;
    OK
}
/// 子项都是简单元素，没有自己的对象。
unsafe extern "system" fn get_child(_: This, _: Var, out: *mut This) -> Hr {
    *out = null_mut();
    NONE
}
unsafe extern "system" fn name(_: This, v: Var, out: *mut Bstr) -> Hr {
    let text = match child(v) {
        0 => crate::ui::title().to_string(),
        n => match seen().get(n - 1) {
            Some(s) => s.label.clone(),
            None => return BAD,
        },
    };
    *out = SysAllocString(crate::win::wide(&text).as_ptr());
    OK
}
unsafe extern "system" fn no_text(_: This, _: Var, out: *mut Bstr) -> Hr {
    *out = null_mut();
    NONE
}
unsafe extern "system" fn role(_: This, v: Var, out: *mut Var) -> Hr {
    const LIST: i32 = 0x21;
    const BUTTON: i32 = 0x2b;
    *out = int(if child(v) == 0 { LIST } else { BUTTON });
    OK
}
unsafe extern "system" fn status(_: This, v: Var, out: *mut Var) -> Hr {
    const FOCUSABLE: i32 = 0x100000;
    const FOCUSED: i32 = 4;
    let on = child(v).checked_sub(1).is_some_and(|n| seen().get(n).is_some_and(|s| s.focus));
    *out = int(FOCUSABLE | if on { FOCUSED } else { 0 });
    OK
}
unsafe extern "system" fn help_topic(_: This, _: *mut Bstr, _: Var, _: *mut i32) -> Hr {
    NOT_IMPL
}
unsafe extern "system" fn focus(_: This, out: *mut Var) -> Hr {
    *out = int(seen().iter().position(|s| s.focus).map_or(0, |n| n as i32 + 1));
    OK
}
unsafe extern "system" fn selection(_: This, out: *mut Var) -> Hr {
    *out = Var { kind: 0, ..int(0) };
    NONE
}
unsafe extern "system" fn action_name(this: This, v: Var, out: *mut Bstr) -> Hr {
    if child(v) == 0 { no_text(this, v, out) } else { name(this, v, out) }
}
unsafe extern "system" fn select(_: This, _: i32, _: Var) -> Hr {
    NOT_IMPL
}
unsafe extern "system" fn location(_: This, x: *mut i32, y: *mut i32, w: *mut i32, h: *mut i32, v: Var) -> Hr {
    let mut r: RECT = std::mem::zeroed();
    match child(v) {
        0 => drop(GetWindowRect(window(), &mut r) != 0),
        n => match seen().get(n - 1) {
            Some(s) => r = s.rect,
            None => return BAD,
        },
    }
    (*x, *y, *w, *h) = (r.left, r.top, r.right - r.left, r.bottom - r.top);
    OK
}
unsafe extern "system" fn navigate(_: This, _: i32, _: Var, out: *mut Var) -> Hr {
    selection(null_mut(), out);
    NOT_IMPL
}
unsafe extern "system" fn hit(_: This, x: i32, y: i32, out: *mut Var) -> Hr {
    let p = POINT { x, y };
    let inside = |r: &RECT| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
    *out = int(seen().iter().rposition(|s| inside(&s.rect)).map_or(0, |n| n as i32 + 1));
    OK
}
unsafe extern "system" fn act(_: This, v: Var) -> Hr {
    let Some(n) = child(v).checked_sub(1) else { return BAD };
    press(n);
    OK
}
unsafe extern "system" fn put(_: This, _: Var, _: Bstr) -> Hr {
    NOT_IMPL
}

/// 顺序就是接口规定的函数表顺序，不能改。
#[repr(C)]
struct Table {
    query: unsafe extern "system" fn(This, *const GUID, *mut This) -> Hr,
    count: [unsafe extern "system" fn(This) -> u32; 2],
    type_count: unsafe extern "system" fn(This, *mut u32) -> Hr,
    type_info: unsafe extern "system" fn(This, u32, u32, *mut This) -> Hr,
    ids: unsafe extern "system" fn(This, This, This, u32, u32, This) -> Hr,
    invoke: unsafe extern "system" fn(This, i32, This, u32, u16, This, This, This, This) -> Hr,
    parent: unsafe extern "system" fn(This, *mut This) -> Hr,
    children: unsafe extern "system" fn(This, *mut i32) -> Hr,
    child: unsafe extern "system" fn(This, Var, *mut This) -> Hr,
    name_value_description: [unsafe extern "system" fn(This, Var, *mut Bstr) -> Hr; 3],
    role_state: [unsafe extern "system" fn(This, Var, *mut Var) -> Hr; 2],
    help: unsafe extern "system" fn(This, Var, *mut Bstr) -> Hr,
    help_topic: unsafe extern "system" fn(This, *mut Bstr, Var, *mut i32) -> Hr,
    shortcut: unsafe extern "system" fn(This, Var, *mut Bstr) -> Hr,
    focus_selection: [unsafe extern "system" fn(This, *mut Var) -> Hr; 2],
    action_name: unsafe extern "system" fn(This, Var, *mut Bstr) -> Hr,
    select: unsafe extern "system" fn(This, i32, Var) -> Hr,
    location: unsafe extern "system" fn(This, *mut i32, *mut i32, *mut i32, *mut i32, Var) -> Hr,
    navigate: unsafe extern "system" fn(This, i32, Var, *mut Var) -> Hr,
    hit: unsafe extern "system" fn(This, i32, i32, *mut Var) -> Hr,
    act: unsafe extern "system" fn(This, Var) -> Hr,
    put: [unsafe extern "system" fn(This, Var, Bstr) -> Hr; 2],
}
static TABLE: Table = Table {
    query,
    count: [count, count],
    type_count,
    type_info,
    ids,
    invoke,
    parent,
    children,
    child: get_child,
    name_value_description: [name, no_text, no_text],
    role_state: [role, status],
    help: no_text,
    help_topic,
    shortcut: no_text,
    focus_selection: [focus, selection],
    action_name,
    select,
    location,
    navigate,
    hit,
    act,
    put: [put, put],
};
static OBJECT: &Table = &TABLE;

/// 回答 WM_GETOBJECT。
pub fn object(wp: usize) -> isize {
    unsafe { LresultFromObject(&IID_ACCESSIBLE, wp, &OBJECT as *const &Table as This) }
}
