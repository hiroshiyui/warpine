// SPDX-License-Identifier: GPL-3.0-or-later

//! The colours of controls: `WinQueryControlColors`, `WinSetControlColors`
//! and `WM_CTLCOLORCHANGE` (PM Reference, *Colors Used by PM Controls*).
//!
//! Each type of control (`CCT_*`) uses some colours (`CCI_*`), each with a
//! presentation parameter and a default. What a control is drawn in is, in
//! this order: its presentation parameter, inherited ones included; the
//! application's colour, set for the thread that made the control; the
//! global one, which is the session's; the default.
//!
//! [`WindowManager::pres_color`] asks here when there is no presentation
//! parameter, so that a control honours a control colour where it honours
//! the parameter.
//!
//! Warpine's own (unverified):
//! * a thread's colours end with its message queue;
//! * a call with one wrong index, type or value changes nothing; the value
//!   may also be `CLR_ERROR`, the default of a container's icon text;
//! * `WinSetControlColors` answers TRUE, `WinQueryControlColors` how many
//!   it filled;
//! * a package changes its own programs' colours only (ADR-0165);
//! * of a window of its own class a program sets and asks the colours of
//!   the type it names;
//! * where two colours share a presentation parameter (a field's text and
//!   that of one only read), a window has the one that holds for it: the
//!   other is not set in it, and is asked for as the type's.

use std::collections::{BTreeMap, HashMap};

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::pm_presparam::*;
use super::pm_records::syscolors::sys_color_slot;
use super::pm_window::is_desktop;
use super::pm_types::WindowManager;
use super::{ApiResult, Loader};
use crate::desktop::proto::ControlColor;

// The types of controls.
pub const CCT_STATIC: u32 = 1;
pub const CCT_STATICTEXT: u32 = 2;
pub const CCT_GROUPBOX: u32 = 3;
pub const CCT_PUSHBUTTON: u32 = 4;
pub const CCT_CHECKBOX: u32 = 5;
pub const CCT_RADIOBUTTON: u32 = 6;
pub const CCT_ENTRYFIELD: u32 = 7;
pub const CCT_LISTBOX: u32 = 8;
pub const CCT_COMBOBOX: u32 = 9;
pub const CCT_SCROLLBAR: u32 = 10;
pub const CCT_FRAME: u32 = 11;
pub const CCT_MENU: u32 = 12;
pub const CCT_TITLEBAR: u32 = 13;
pub const CCT_SPINBUTTON: u32 = 14;
pub const CCT_SLIDER: u32 = 15;
pub const CCT_CIRCULARSLIDER: u32 = 16;
pub const CCT_VALUESET: u32 = 17;
pub const CCT_MLE: u32 = 18;
pub const CCT_CONTAINER: u32 = 19;
pub const CCT_NOTEBOOK: u32 = 20;

// The colours of a control.
const CCI_FOREGROUND: u32 = 1;
const CCI_FOREGROUNDREADONLY: u32 = 2;
const CCI_BACKGROUND: u32 = 3;
const CCI_BACKGROUNDDIALOG: u32 = 4;
const CCI_DISABLEDFOREGROUND: u32 = 5;
const CCI_DISABLEDFOREGROUNDREADONLY: u32 = 6;
const CCI_DISABLEDBACKGROUND: u32 = 7;
const CCI_DISABLEDBACKGROUNDDIALOG: u32 = 8;
const CCI_HIGHLIGHTFOREGROUND: u32 = 9;
const CCI_HIGHLIGHTBACKGROUND: u32 = 10;
const CCI_HIGHLIGHTBACKGROUNDDIALOG: u32 = 11;
const CCI_INACTIVEFOREGROUND: u32 = 12;
const CCI_INACTIVEFOREGROUNDDIALOG: u32 = 13;
const CCI_INACTIVEBACKGROUND: u32 = 14;
const CCI_INACTIVEBACKGROUNDTEXT: u32 = 15;
const CCI_ACTIVEFOREGROUND: u32 = 16;
const CCI_ACTIVEFOREGROUNDDIALOG: u32 = 17;
const CCI_ACTIVEBACKGROUND: u32 = 18;
const CCI_ACTIVEBACKGROUNDTEXT: u32 = 19;
const CCI_PAGEBACKGROUND: u32 = 20;
const CCI_PAGEFOREGROUND: u32 = 21;
const CCI_FIELDBACKGROUND: u32 = 22;
const CCI_BORDER: u32 = 23;
const CCI_BORDERLIGHT: u32 = 24;
const CCI_BORDERDARK: u32 = 25;
const CCI_BORDER2: u32 = 26;
const CCI_BORDER2LIGHT: u32 = 27;
const CCI_BORDER2DARK: u32 = 28;
const CCI_BORDERDEFAULT: u32 = 29;
const CCI_BUTTONBACKGROUND: u32 = 30;
const CCI_BUTTONBORDERLIGHT: u32 = 32;
const CCI_BUTTONBORDERDARK: u32 = 33;
const CCI_ARROW: u32 = 34;
const CCI_DISABLEDARROW: u32 = 35;
const CCI_ARROWBORDERLIGHT: u32 = 36;
const CCI_ARROWBORDERDARK: u32 = 37;
const CCI_CHECKLIGHT: u32 = 38;
const CCI_CHECKMIDDLE: u32 = 39;
const CCI_CHECKDARK: u32 = 40;
const CCI_ICONFOREGROUND: u32 = 41;
const CCI_ICONBACKGROUND: u32 = 42;
const CCI_ICONBACKGROUNDDESKTOP: u32 = 43;
const CCI_ICONHILITEFOREGROUND: u32 = 44;
const CCI_ICONHILITEBACKGROUND: u32 = 45;
const CCI_MAJORTABFOREGROUND: u32 = 46;
const CCI_MAJORTABBACKGROUND: u32 = 47;
const CCI_MINORTABFOREGROUND: u32 = 48;
const CCI_MINORTABBACKGROUND: u32 = 49;

// The presentation parameters only these colours name.
const PP_ICONTEXTBACKGROUNDCOLOR: u32 = 49;
const PP_BORDERDEFAULTCOLOR: u32 = 56;
const PP_FIELDBACKGROUNDCOLOR: u32 = 57;
const PP_ARROWBORDERLIGHTCOLOR: u32 = 62;
const PP_ARROWBORDERDARKCOLOR: u32 = 63;
const PP_CHECKLIGHTCOLOR: u32 = 65;
const PP_CHECKMIDDLECOLOR: u32 = 66;
const PP_CHECKDARKCOLOR: u32 = 67;
const PP_PAGEFOREGROUNDCOLOR: u32 = 68;
const PP_PAGEBACKGROUNDCOLOR: u32 = 69;
const PP_MAJORTABFOREGROUNDCOLOR: u32 = 70;
const PP_MAJORTABBACKGROUNDCOLOR: u32 = 71;
const PP_MINORTABFOREGROUNDCOLOR: u32 = 72;
const PP_MINORTABBACKGROUNDCOLOR: u32 = 73;

const CCF_APPLICATION: u32 = 0x0001;
const CCF_COUNTCOLORS: u32 = 0x0010;
const CCF_ALLCOLORS: u32 = 0x0020;
/// Written for an index the type of control does not use.
const CCV_NOTFOUND: u32 = -125i32 as u32;
/// Set: the colour stays as it is.
const CCV_IGNORE: u32 = -126i32 as u32;
/// Set: the colour is the default again.
pub const CCV_DEFAULT: u32 = -127i32 as u32;
/// The control colours changed: sent to every window.
pub const WM_CTLCOLORCHANGE: u32 = 0x0129;
/// The bytes of a `CTLCOLOR`: an index and a value.
const CTLCOLOR_SIZE: usize = 8;
/// The most items read of one call; the last for a colour counts.
const MAX_ITEMS: u32 = 1024;

const WHITE: i32 = 0x00FF_FFFF;
const BLACK: i32 = 0;
const BLUE: i32 = 0x0000_00FF;
/// `RGB_DARKGRAY` and `RGB_LIGHTGRAY`, which the reference says no header
/// defines.
const DARK: i32 = 0x0080_8080;
const LIGHT: i32 = 0x00CC_CCCC;
/// `CLR_ERROR`: nothing is drawn.
const CLEAR: i32 = -255;

/// A colour's index, its presentation parameter and its default, an RGB
/// value or a `SYSCLR_*` index.
type Use = (u32, u32, i32);
/// What the controls of each type use, by `CCT_*` from 1 on.
#[rustfmt::skip]
const USES: [&[Use]; CCT_NOTEBOOK as usize] = [
    // CCT_STATIC
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_BACKGROUNDDIALOG, PP_BACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWFRAME),
        (CCI_DISABLEDBACKGROUND, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_BACKGROUND),
    ],
    // CCT_STATICTEXT
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_BACKGROUNDDIALOG, PP_BACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWSTATICTEXT),
    ],
    // CCT_GROUPBOX
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_BACKGROUNDDIALOG, PP_BACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWSTATICTEXT),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK),
    ],
    // CCT_PUSHBUTTON
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_MENUTEXT), (CCI_DISABLEDBACKGROUND, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE),
        (CCI_DISABLEDFOREGROUND, PP_DISABLEDFOREGROUNDCOLOR, SYSCLR_MENUTEXT), (CCI_BORDERDEFAULT, PP_BORDERDEFAULTCOLOR, SYSCLR_BUTTONDEFAULT), (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT),
        (CCI_BORDERDARK, PP_BORDERDARKCOLOR, SYSCLR_BUTTONDARK),
    ],
    // CCT_CHECKBOX
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_BACKGROUNDDIALOG, PP_BACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_MENUTEXT),
        (CCI_DISABLEDBACKGROUND, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_DISABLEDBACKGROUNDDIALOG, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_DISABLEDFOREGROUND, PP_DISABLEDFOREGROUNDCOLOR, SYSCLR_MENUTEXT),
        (CCI_HIGHLIGHTBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_HIGHLIGHTBACKGROUNDDIALOG, PP_HILITEBACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_HIGHLIGHTFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_MENUTEXT),
    ],
    // CCT_RADIOBUTTON
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_BACKGROUNDDIALOG, PP_BACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_MENUTEXT),
        (CCI_DISABLEDBACKGROUND, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_DISABLEDBACKGROUNDDIALOG, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_DISABLEDFOREGROUND, PP_DISABLEDFOREGROUNDCOLOR, SYSCLR_MENUTEXT),
        (CCI_HIGHLIGHTBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_HIGHLIGHTBACKGROUNDDIALOG, PP_HILITEBACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_HIGHLIGHTFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_MENUTEXT),
    ],
    // CCT_ENTRYFIELD
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_ENTRYFIELD), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_FOREGROUNDREADONLY, PP_FOREGROUNDCOLOR, SYSCLR_OUTPUTTEXT),
        (CCI_DISABLEDBACKGROUND, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_ENTRYFIELD), (CCI_DISABLEDFOREGROUND, PP_DISABLEDFOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_DISABLEDFOREGROUNDREADONLY, PP_DISABLEDFOREGROUNDCOLOR, SYSCLR_OUTPUTTEXT),
        (CCI_HIGHLIGHTBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_HILITEBACKGROUND), (CCI_HIGHLIGHTFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_HILITEFOREGROUND), (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE),
        (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, LIGHT), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK),
    ],
    // CCT_LISTBOX
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_ENTRYFIELD), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_DISABLEDBACKGROUND, PP_DISABLEDBACKGROUNDCOLOR, SYSCLR_ENTRYFIELD),
        (CCI_DISABLEDFOREGROUND, PP_DISABLEDFOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_HIGHLIGHTBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_HILITEBACKGROUND), (CCI_HIGHLIGHTFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_HILITEFOREGROUND),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, LIGHT),
        (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK), (CCI_FIELDBACKGROUND, PP_FIELDBACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND),
    ],
    // CCT_COMBOBOX
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_ENTRYFIELD), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE),
        (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, LIGHT), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK),
        (CCI_BUTTONBACKGROUND, PP_BUTTONBACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_BUTTONBORDERLIGHT, PP_BUTTONBORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT), (CCI_BUTTONBORDERDARK, PP_BUTTONBORDERDARKCOLOR, SYSCLR_BUTTONDARK),
        (CCI_ARROW, PP_ARROWCOLOR, BLACK),
    ],
    // CCT_SCROLLBAR
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_SCROLLBAR), (CCI_DISABLEDBACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND), (CCI_BORDER, PP_BORDERCOLOR, SYSCLR_WINDOWFRAME),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, WHITE),
        (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK), (CCI_BUTTONBACKGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_BUTTONBORDERLIGHT, PP_BUTTONBORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT),
        (CCI_BUTTONBORDERDARK, PP_BUTTONBORDERDARKCOLOR, SYSCLR_BUTTONDARK), (CCI_ARROW, PP_ARROWCOLOR, BLACK),
    ],
    // CCT_FRAME
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_BACKGROUNDDIALOG, PP_BACKGROUNDCOLOR, SYSCLR_DIALOGBACKGROUND), (CCI_INACTIVEFOREGROUND, PP_INACTIVECOLOR, SYSCLR_INACTIVEBORDER),
        (CCI_INACTIVEFOREGROUNDDIALOG, PP_INACTIVECOLOR, SYSCLR_INACTIVEBORDER), (CCI_ACTIVEFOREGROUND, PP_ACTIVECOLOR, SYSCLR_ACTIVEBORDER), (CCI_ACTIVEFOREGROUNDDIALOG, PP_ACTIVECOLOR, SYSCLR_ACTIVEBORDER),
        (CCI_BORDER, PP_BORDERCOLOR, SYSCLR_WINDOWFRAME), (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK),
        (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, DARK), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK), (CCI_ICONFOREGROUND, PP_INACTIVETEXTFGNDCOLOR, SYSCLR_ICONTEXT),
        (CCI_ICONBACKGROUND, PP_INACTIVETEXTBGNDCOLOR, SYSCLR_APPWORKSPACE), (CCI_ICONBACKGROUNDDESKTOP, PP_INACTIVETEXTBGNDCOLOR, SYSCLR_BACKGROUND), (CCI_ICONHILITEFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_HILITEFOREGROUND),
        (CCI_ICONHILITEBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_HILITEBACKGROUND),
    ],
    // CCT_MENU
    &[
        (CCI_BACKGROUND, PP_MENUBACKGROUNDCOLOR, SYSCLR_MENU), (CCI_FOREGROUND, PP_MENUFOREGROUNDCOLOR, SYSCLR_MENUTEXT), (CCI_DISABLEDBACKGROUND, PP_MENUDISABLEDBGNDCOLOR, SYSCLR_MENU),
        (CCI_DISABLEDFOREGROUND, PP_MENUDISABLEDFGNDCOLOR, SYSCLR_MENUDISABLEDTEXT), (CCI_HIGHLIGHTBACKGROUND, PP_MENUHILITEBGNDCOLOR, SYSCLR_MENUHILITEBGND), (CCI_HIGHLIGHTFOREGROUND, PP_MENUHILITEFGNDCOLOR, SYSCLR_MENUHILITE),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, DARK),
        (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK), (CCI_ARROW, PP_ARROWCOLOR, DARK), (CCI_ARROWBORDERLIGHT, PP_ARROWBORDERLIGHTCOLOR, WHITE),
        (CCI_ARROWBORDERDARK, PP_ARROWBORDERDARKCOLOR, BLACK), (CCI_CHECKLIGHT, PP_CHECKLIGHTCOLOR, WHITE), (CCI_CHECKMIDDLE, PP_CHECKMIDDLECOLOR, DARK),
        (CCI_CHECKDARK, PP_CHECKDARKCOLOR, BLACK),
    ],
    // CCT_TITLEBAR
    &[
        (CCI_INACTIVEFOREGROUND, PP_INACTIVETEXTFGNDCOLOR, SYSCLR_INACTIVETITLETEXT), (CCI_INACTIVEBACKGROUND, PP_INACTIVECOLOR, SYSCLR_INACTIVETITLE), (CCI_INACTIVEBACKGROUNDTEXT, PP_INACTIVETEXTBGNDCOLOR, SYSCLR_INACTIVETITLETEXT),
        (CCI_ACTIVEFOREGROUND, PP_ACTIVETEXTFGNDCOLOR, SYSCLR_ACTIVETITLETEXT), (CCI_ACTIVEBACKGROUND, PP_ACTIVECOLOR, SYSCLR_ACTIVETITLE), (CCI_ACTIVEBACKGROUNDTEXT, PP_ACTIVETEXTBGNDCOLOR, SYSCLR_ACTIVETITLETEXTBGND),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK),
    ],
    // CCT_SPINBUTTON
    &[
        (CCI_BORDER, PP_BORDERCOLOR, BLACK), (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK),
        (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, LIGHT), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK), (CCI_BUTTONBACKGROUND, PP_BUTTONBACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE),
        (CCI_BUTTONBORDERLIGHT, PP_BUTTONBORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT), (CCI_BUTTONBORDERDARK, PP_BUTTONBORDERDARKCOLOR, SYSCLR_BUTTONDARK), (CCI_ARROW, PP_ARROWCOLOR, BLACK),
    ],
    // CCT_SLIDER
    &[
        (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_BACKGROUND, PP_HILITEBACKGROUNDCOLOR, 0xAA), (CCI_BORDER, PP_BORDERCOLOR, BLACK),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, WHITE),
        (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, DARK), (CCI_BUTTONBACKGROUND, PP_BUTTONBACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_BUTTONBORDERLIGHT, PP_BUTTONBORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT),
        (CCI_BUTTONBORDERDARK, PP_BUTTONBORDERDARKCOLOR, SYSCLR_BUTTONDARK), (CCI_ARROW, PP_ARROWCOLOR, BLACK),
    ],
    // CCT_CIRCULARSLIDER
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_BORDER, PP_BORDERCOLOR, BLACK),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2, PP_BORDER2COLOR, SYSCLR_BUTTONMIDDLE),
        (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, WHITE), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, SYSCLR_BUTTONMIDDLE), (CCI_BUTTONBACKGROUND, PP_BUTTONBACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE),
        (CCI_BUTTONBORDERLIGHT, PP_BUTTONBORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT), (CCI_BUTTONBORDERDARK, PP_BUTTONBORDERDARKCOLOR, SYSCLR_BUTTONDARK), (CCI_ARROW, PP_ARROWCOLOR, BLACK),
        (CCI_DISABLEDARROW, PP_ARROWDISABLEDCOLOR, SYSCLR_BUTTONDARK),
    ],
    // CCT_VALUESET
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_BORDER, PP_BORDERCOLOR, SYSCLR_WINDOWFRAME),
        (CCI_BORDERDEFAULT, PP_HILITEBACKGROUNDCOLOR, SYSCLR_HILITEBACKGROUND),
    ],
    // CCT_MLE
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_ENTRYFIELD), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_FOREGROUNDREADONLY, PP_FOREGROUNDCOLOR, SYSCLR_OUTPUTTEXT),
        (CCI_HIGHLIGHTBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_HILITEBACKGROUND), (CCI_HIGHLIGHTFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_HILITEFOREGROUND), (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE),
        (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, LIGHT), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, BLACK),
        (CCI_FIELDBACKGROUND, PP_FIELDBACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND),
    ],
    // CCT_CONTAINER
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_WINDOW), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_ICONFOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_ICONTEXT),
        (CCI_ICONBACKGROUND, PP_ICONTEXTBACKGROUNDCOLOR, CLEAR), (CCI_HIGHLIGHTBACKGROUND, PP_HILITEBACKGROUNDCOLOR, SYSCLR_HILITEBACKGROUND), (CCI_HIGHLIGHTFOREGROUND, PP_HILITEFOREGROUNDCOLOR, SYSCLR_HILITEFOREGROUND),
        (CCI_PAGEBACKGROUND, PP_PAGEBACKGROUNDCOLOR, WHITE), (CCI_PAGEFOREGROUND, PP_PAGEFOREGROUNDCOLOR, BLACK), (CCI_BUTTONBORDERLIGHT, PP_BUTTONBORDERLIGHTCOLOR, SYSCLR_BUTTONLIGHT),
        (CCI_BUTTONBORDERDARK, PP_BUTTONBORDERDARKCOLOR, SYSCLR_BUTTONDARK), (CCI_BORDERDEFAULT, PP_BORDERDEFAULTCOLOR, BLACK), (CCI_BUTTONBACKGROUND, PP_BUTTONBACKGROUNDCOLOR, SYSCLR_BUTTONMIDDLE),
        (CCI_BORDER2, PP_BORDER2COLOR, BLACK), (CCI_FIELDBACKGROUND, PP_FIELDBACKGROUNDCOLOR, SYSCLR_SCROLLBAR), (CCI_MAJORTABFOREGROUND, PP_MAJORTABFOREGROUNDCOLOR, SYSCLR_WINDOWTEXT),
        (CCI_MINORTABBACKGROUND, PP_MINORTABBACKGROUNDCOLOR, SYSCLR_PAGEBACKGROUND), (CCI_MINORTABFOREGROUND, PP_MINORTABFOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_CHECKDARK, PP_CHECKDARKCOLOR, BLACK),
        (CCI_ARROW, PP_ARROWCOLOR, BLUE),
    ],
    // CCT_NOTEBOOK
    &[
        (CCI_BACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND), (CCI_FOREGROUND, PP_FOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_FIELDBACKGROUND, PP_BACKGROUNDCOLOR, SYSCLR_FIELDBACKGROUND),
        (CCI_PAGEBACKGROUND, PP_PAGEBACKGROUNDCOLOR, SYSCLR_PAGEBACKGROUND), (CCI_BORDERDEFAULT, PP_HILITEBACKGROUNDCOLOR, SYSCLR_BUTTONDEFAULT), (CCI_BORDER, PP_BORDERCOLOR, SYSCLR_WINDOWFRAME),
        (CCI_BORDERLIGHT, PP_BORDERLIGHTCOLOR, WHITE), (CCI_BORDERDARK, PP_BORDERDARKCOLOR, DARK), (CCI_BORDER2, PP_BORDER2COLOR, SYSCLR_FIELDBACKGROUND),
        (CCI_BORDER2LIGHT, PP_BORDER2LIGHTCOLOR, WHITE), (CCI_BORDER2DARK, PP_BORDER2DARKCOLOR, DARK), (CCI_MAJORTABBACKGROUND, PP_MAJORTABBACKGROUNDCOLOR, SYSCLR_PAGEBACKGROUND),
        (CCI_MAJORTABFOREGROUND, PP_MAJORTABFOREGROUNDCOLOR, SYSCLR_WINDOWTEXT), (CCI_MINORTABBACKGROUND, PP_MINORTABBACKGROUNDCOLOR, SYSCLR_PAGEBACKGROUND), (CCI_MINORTABFOREGROUND, PP_MINORTABFOREGROUNDCOLOR, SYSCLR_WINDOWTEXT),
        (CCI_CHECKDARK, PP_CHECKDARKCOLOR, BLACK), (CCI_ARROW, PP_ARROWCOLOR, BLUE),
    ],
];

/// The colours controls of type `cct` use; none for no such type.
fn uses(cct: u32) -> &'static [Use] {
    (cct as usize).checked_sub(1).and_then(|i| USES.get(i)).copied().unwrap_or_default()
}

/// Whether `value` is a colour a control can have.
fn is_color(value: u32) -> bool {
    value <= 0x00FF_FFFF || value == CLEAR as u32 || sys_color_slot(value as i32).is_some()
}

/// The colours set for types of controls.
pub type Colors = BTreeMap<(u32, u32), u32>;

/// Set `changes` in `colors`, each `(type, index, value)` with
/// `CCV_DEFAULT` for none, those that name no colour left out; whether
/// something changed.
pub fn change(colors: &mut Colors, changes: &[ControlColor]) -> bool {
    let mut changed = false;
    for &(cct, cci, value) in changes {
        if !uses(cct).iter().any(|u| u.0 == cci) { continue; }
        changed |= match value {
            CCV_DEFAULT => colors.remove(&(cct, cci)).is_some(),
            v if is_color(v) => colors.insert((cct, cci), v) != Some(v),
            _ => false,
        };
    }
    changed
}

/// `colors` as they are sent.
pub fn listed(colors: &Colors) -> Vec<ControlColor> { colors.iter().map(|(&(t, i), &v)| (t, i, v)).collect() }

/// The control colours this program's windows are drawn in.
#[derive(Default)]
pub struct ControlColors {
    global: Colors,
    /// By the message queue of the thread that set them.
    own: HashMap<u32, Colors>,
    /// This program's changes of the global ones the session has not
    /// answered.
    unanswered: u32,
}

impl ControlColors {
    /// The colour `cci` of controls of type `cct` with queue `hmq`, when it
    /// was set.
    fn get(&self, hmq: Option<u32>, cct: u32, cci: u32) -> Option<u32> {
        hmq.and_then(|q| self.own.get(&q)).and_then(|c| c.get(&(cct, cci)))
            .or_else(|| self.global.get(&(cct, cci))).copied()
    }

    /// Message queue `hmq` is gone.
    pub fn forget_queue(&mut self, hmq: u32) { self.own.remove(&hmq); }
}

impl WindowManager {
    /// The type of control `hwnd` is (`CCT_*`); 0: none.
    pub(super) fn control_type(&self, hwnd: u32) -> u32 {
        if self.is_frame(hwnd) { return CCT_FRAME; }
        let Some(w) = self.get_window(hwnd) else { return 0 };
        match w.class_name.as_str() {
            "WC_STATIC" => match w.style & super::pm_static::SS_KIND_MASK {
                SS_TEXT => CCT_STATICTEXT,
                SS_GROUPBOX => CCT_GROUPBOX,
                _ => CCT_STATIC,
            },
            "WC_BUTTON" => match w.style & BS_PRIMARYSTYLES {
                BS_CHECKBOX | BS_AUTOCHECKBOX | BS_3STATE | BS_AUTO3STATE => CCT_CHECKBOX,
                BS_RADIOBUTTON | BS_AUTORADIOBUTTON => CCT_RADIOBUTTON,
                _ => CCT_PUSHBUTTON,
            },
            "WC_ENTRYFIELD" => CCT_ENTRYFIELD,
            "WC_LISTBOX" => CCT_LISTBOX,
            "WC_COMBOBOX" => CCT_COMBOBOX,
            "WC_SCROLLBAR" => CCT_SCROLLBAR,
            "WC_MENU" | "#Menu" => CCT_MENU,
            "WC_TITLEBAR" => CCT_TITLEBAR,
            "WC_SPINBUTTON" => CCT_SPINBUTTON,
            "WC_SLIDER" => CCT_SLIDER,
            "WC_CIRCULARSLIDER" => CCT_CIRCULARSLIDER,
            "WC_VALUESET" => CCT_VALUESET,
            "WC_MLE" => CCT_MLE,
            "WC_CONTAINER" => CCT_CONTAINER,
            "WC_NOTEBOOK" => CCT_NOTEBOOK,
            _ => 0,
        }
    }

    /// The RGB colour set for controls such as `hwnd` where presentation
    /// parameter `pp` would say it, when one was: the one for dialogs in a
    /// dialog and the one for fields that are only read in those, where the
    /// type has one. The parts of a combination box have its colours.
    pub(super) fn control_color(&self, hwnd: u32, pp: u32) -> Option<u32> {
        if self.control_colors.global.is_empty() && self.control_colors.own.is_empty() { return None; }
        let (cct, hmq) = (self.control_type(self.combo_of(hwnd).unwrap_or(hwnd)), self.find_hmq_for_hwnd(hwnd));
        let value = self.control_colors.get(hmq, cct, self.index_that_holds(hwnd, cct, pp)?)?;
        // (`CLR_ERROR`, nothing drawn: as if none was set.)
        if value <= 0x00FF_FFFF { Some(value) } else { self.sys_colors.get(value as i32) }
    }

    /// Which of the colours of type `cct` that presentation parameter `pp`
    /// says is `hwnd`'s.
    fn index_that_holds(&self, hwnd: u32, cct: u32, pp: u32) -> Option<u32> {
        let of_pp = || uses(cct).iter().filter(|u| u.1 == pp).map(|u| u.0);
        let reads_only = match cct {
            CCT_ENTRYFIELD => self.get_window(hwnd)?.style & ES_READONLY != 0,
            CCT_MLE => self.get_window(hwnd)?.style & MLS_READONLY != 0,
            _ => false,
        };
        let special = |cci: u32| match cci {
            CCI_BACKGROUNDDIALOG | CCI_DISABLEDBACKGROUNDDIALOG | CCI_HIGHLIGHTBACKGROUNDDIALOG
            | CCI_INACTIVEFOREGROUNDDIALOG | CCI_ACTIVEFOREGROUNDDIALOG => Some(self.in_dialog(hwnd)),
            CCI_FOREGROUNDREADONLY | CCI_DISABLEDFOREGROUNDREADONLY => Some(reads_only),
            _ => None,
        };
        of_pp().find(|&c| special(c) == Some(true)).or_else(|| of_pp().find(|&c| special(c).is_none()))
    }

    /// The global colours are `colors`: another program's doing, or the
    /// answer to a change of this one's (`answers`). While one of those is
    /// not answered the session's table may be older than this program's:
    /// the answer brings what both led to.
    pub(crate) fn take_control_colors(&mut self, answers: bool, colors: &[ControlColor]) {
        if answers { self.control_colors.unanswered = self.control_colors.unanswered.saturating_sub(1); }
        if self.control_colors.unanswered != 0 { return; }
        let mut now = Colors::new();
        change(&mut now, colors);
        if now == self.control_colors.global { return; }
        self.control_colors.global = now;
        for (h, _) in self.control_colors_changed() { self.post_msg(h, WM_CTLCOLORCHANGE, 0, 0); }
    }

    /// A change of this program's was not sent (a package's, or there is no
    /// session).
    pub(crate) fn control_colors_kept(&mut self) { self.control_colors.unanswered = self.control_colors.unanswered.saturating_sub(1); }

    /// The server that was to answer is gone; what it had not taken is sent
    /// to the next one again, and every answer is taken.
    pub(crate) fn control_colors_new_server(&mut self) { self.control_colors.unanswered = 0; }

    /// The controls repaint; the windows that hear of it, with their
    /// procedures.
    fn control_colors_changed(&mut self) -> Vec<(u32, u32)> {
        self.redraw_controls();
        let mut told: Vec<(u32, u32)> = self.windows().filter(|w| w.pfn_wp != 0).map(|w| (w.handle, w.pfn_wp)).collect();
        told.sort_unstable();
        told
    }
}

/// What `WinSetControlColors` is to do with one window's presentation
/// parameters: those that changed.
fn set_params(params: &mut PresParams, cct: u32, items: &[(u32, u32)]) -> Option<Vec<u32>> {
    let mut changed = Vec::new();
    for &(cci, value) in items {
        let &(_, pp, _) = uses(cct).iter().find(|u| u.0 == cci)?;
        let by_index = index_attr(pp);
        let had = params.remove(pp) | by_index.is_some_and(|i| params.remove(i));
        match value {
            CCV_DEFAULT => if had { changed.push(pp) },
            v => {
                // A system colour stays one, where the parameter can say so.
                let id = if v > 0x00FF_FFFF { by_index.unwrap_or(pp) } else { pp };
                if !params.set(id, &v.to_le_bytes()) { return None; }
                changed.push(id);
            }
        }
    }
    changed.sort_unstable();
    changed.dedup();
    Some(changed)
}

impl Loader {
    /// The `count` `CTLCOLOR`s at `p`.
    fn read_control_colors(&self, p: GuestPtr, count: u32) -> Option<Vec<(u32, u32)>> {
        if count > MAX_ITEMS { return None; }
        if count == 0 { return Some(Vec::new()); }
        let bytes = self.read_bytes_at(p, count as usize * CTLCOLOR_SIZE).filter(|_| !p.is_null())?;
        Some(bytes.as_chunks::<CTLCOLOR_SIZE>().0.iter().map(|&[a, b, c, d, e, f, g, h]| {
            (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]))
        }).collect())
    }

    /// WinQueryControlColors(HWND hwnd, LONG clrType, ULONG fCtlColor,
    /// ULONG cCtlColor, PCTLCOLOR pCtlColor) -> LONG
    pub(crate) fn win_query_control_colors(&self, tid: u32, args: [u32; 4], p: GuestPtr) -> ApiResult {
        let [hwnd, cct, flags, count] = args;
        let Some(wm) = self.checked_hwnd(tid, hwnd, true) else { return ApiResult::Normal(0) };
        let fail = |wm, error| { drop(wm); self.pm_fail(tid, error) };
        if flags & !(CCF_APPLICATION | CCF_COUNTCOLORS | CCF_ALLCOLORS) != 0 { return fail(wm, PMERR_INVALID_FLAG); }
        let used = uses(cct);
        if used.is_empty() { return fail(wm, PMERR_PARAMETER_OUT_OF_RANGE); }
        if flags & CCF_COUNTCOLORS != 0 { return ApiResult::Normal(used.len() as u32); }
        drop(wm);
        // Guest memory is not read under the lock.
        let asked: Vec<u32> = if flags & CCF_ALLCOLORS != 0 { used.iter().take(count as usize).map(|u| u.0).collect() }
            else if let Some(items) = self.read_control_colors(p, count) { items.into_iter().map(|(cci, _)| cci).collect() }
            else { return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE) };
        let of_window = !is_desktop(hwnd);
        let bytes: Vec<u8> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let hmq = if of_window { wm.find_hmq_for_hwnd(hwnd) } else if flags & CCF_APPLICATION != 0 { wm.thread_queue(tid) } else { None };
            asked.iter().flat_map(|&cci| {
                let value = used.iter().find(|u| u.0 == cci).map_or(CCV_NOTFOUND, |&(_, pp, default)| {
                    (of_window && wm.index_that_holds(hwnd, cct, pp) == Some(cci)).then(|| wm.pres_param_color(hwnd, pp, false)).flatten()
                        .or_else(|| wm.control_colors.get(hmq, cct, cci)).unwrap_or(default as u32)
                });
                [cci.to_le_bytes(), value.to_le_bytes()].concat()
            }).collect()
        };
        if !bytes.is_empty() && (p.is_null() || self.write_bytes_at(p, &bytes).is_none()) {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        }
        ApiResult::Normal(asked.len() as u32)
    }

    /// WinSetControlColors(HWND hwnd, LONG clrType, ULONG fCtlColor,
    /// ULONG cCtlColor, PCTLCOLOR pCtlColor) -> LONG
    pub(crate) fn win_set_control_colors(&self, tid: u32, args: [u32; 4], p: GuestPtr) -> ApiResult {
        let [hwnd, cct, flags, count] = args;
        let items = self.read_control_colors(p, count);
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, true) else { return ApiResult::Normal(0) };
        let fail = |wm, error| { drop(wm); self.pm_fail(tid, error) };
        if flags & !CCF_APPLICATION != 0 { return fail(wm, PMERR_INVALID_FLAG); }
        let used = uses(cct);
        let items = match items {
            Some(items) if !used.is_empty() && items.iter().all(|&(cci, v)| {
                used.iter().any(|u| u.0 == cci) && (matches!(v, CCV_DEFAULT | CCV_IGNORE) || is_color(v))
            }) => items.into_iter().filter(|&(_, v)| v != CCV_IGNORE).collect::<BTreeMap<_, _>>(),
            _ => return fail(wm, PMERR_PARAMETER_OUT_OF_RANGE),
        };
        if !is_desktop(hwnd) {
            let items: Vec<(u32, u32)> = items.into_iter()
                .filter(|&(cci, _)| used.iter().any(|u| u.0 == cci && wm.index_that_holds(hwnd, cct, u.1) == Some(cci))).collect();
            let changed = wm.get_window_mut(hwnd).map(|w| {
                let mut params = w.pres_params.clone();
                let changed = set_params(&mut params, cct, &items);
                if changed.is_some() { w.pres_params = params; }
                changed
            });
            let Some(Some(changed)) = changed else { return fail(wm, PMERR_PARAMETER_OUT_OF_RANGE) };
            let told: Vec<_> = changed.into_iter()
                .flat_map(|pp| wm.announce_pres_param(hwnd, pp).into_iter().map(move |(h, pfn)| (h, pfn, WM_PRESPARAMCHANGED, pp))).collect();
            drop(wm);
            return self.tell_windows(tid, told, 1);
        }
        let changes: Vec<ControlColor> = items.into_iter().map(|(cci, v)| (cct, cci, v)).collect();
        let changed = if flags & CCF_APPLICATION != 0 {
            let Some(hmq) = wm.thread_queue(tid) else { return fail(wm, PMERR_NO_MSG_QUEUE) };
            change(wm.control_colors.own.entry(hmq).or_default(), &changes)
        } else {
            // The session's other programs follow.
            let sent = wm.gui_tx.as_ref().is_some_and(|tx| tx.send(crate::gui::GUIMessage::ControlColors(changes.clone())).is_ok());
            wm.control_colors.unanswered += u32::from(sent);
            change(&mut wm.control_colors.global, &changes)
        };
        if !changed { return ApiResult::Normal(1); }
        let told = wm.control_colors_changed().into_iter().map(|(h, pfn)| (h, pfn, WM_CTLCOLORCHANGE, 0)).collect();
        drop(wm);
        self.tell_windows(tid, told, 1)
    }

    /// Each `(window, procedure, message, mp1)` of `told`, sent before the
    /// call returns `ret`, to another thread's windows too; a window
    /// without a queue (being made or gone) is posted to.
    pub(super) fn tell_windows(&self, tid: u32, told: Vec<(u32, u32, u32, u32)>, ret: u32) -> ApiResult {
        let mut steps = Vec::new();
        let mut across = false;
        {
            let wm = self.shared.window_mgr.lock_or_recover();
            let own = wm.tid_to_hmq.get(&tid).copied();
            for (h, pfn, msg, mp1) in told {
                let queue = wm.find_hmq_for_hwnd(h);
                if pfn != 0 && queue.is_some() {
                    across |= queue != own;
                    steps.push(CallStep::send(pfn, h, msg, mp1, 0));
                } else {
                    wm.post_msg(h, msg, mp1, 0);
                }
            }
        }
        if steps.is_empty() { return ApiResult::Normal(ret); }
        let mut chain = CallChain::new(tid, steps, false, ChainThen::Return(ret));
        chain.inter_thread_send = across;
        self.start_chain(chain)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_error::error_id;
    use super::super::pm_hook::ChainEnd;
    use super::super::pm_win::tests::minmax_window;
    use super::super::vm_backend::mock::MockVcpu;
    use super::*;

    const ITEMS: u32 = 0x3000;
    const TID: u32 = 1;

    /// What a call answered: its result, the items after it, and `(window,
    /// message, mp1)` of what was sent.
    type Called = (u32, Vec<(u32, u32)>, Vec<(u32, u32, u32)>);

    /// One of the two calls with `items`.
    fn call(l: &Loader, set: bool, args: [u32; 3], items: &[(u32, u32)]) -> Called {
        for (i, &(cci, v)) in items.iter().enumerate() {
            l.guest_write(ITEMS + 8 * i as u32, cci).unwrap();
            l.guest_write(ITEMS + 8 * i as u32 + 4, v).unwrap();
        }
        let (args, p) = ([args[0], args[1], args[2], items.len() as u32], GuestPtr::narrow(ITEMS));
        let mut sent = Vec::new();
        let result = match if set { l.win_set_control_colors(TID, args, p) } else { l.win_query_control_colors(TID, args, p) } {
            ApiResult::Normal(v) => v,
            ApiResult::CallChain(mut chain) => {
                while let Some(step) = chain.steps.pop_front() {
                    let CallStep::Guest { args, .. } = step else { panic!("{step:?}") };
                    sent.push((args[0], args[1], args[2]));
                    chain.returned(0, false);
                }
                match l.finish_chain(&chain) { ChainEnd::Return(v) => v, _ => panic!("it returns") }
            }
            other => panic!("{other:?}"),
        };
        let back = (0..items.len() as u32).map(|i| (l.guest_read(ITEMS + 8 * i).unwrap(), l.guest_read(ITEMS + 8 * i + 4).unwrap())).collect();
        (result, back, sent)
    }

    fn last_error(l: &Loader) -> u32 { super::super::pm_win::tests::call_pmwin_on(l, &mut MockVcpu::new(), TID, 753, &[MOCK_HAB]) }

    fn control(l: &Loader, client: u32, class: &str, style: u32) -> u32 {
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let h = wm.create_window(class.into(), client, hmq);
        let w = wm.get_window_mut(h).unwrap();
        (w.style, w.visible, w.cx, w.cy) = (style, true, 50, 20);
        h
    }

    #[test]
    fn every_type_names_each_colour_once() {
        for (i, used) in USES.iter().enumerate() {
            let mut names: Vec<u32> = used.iter().map(|u| u.0).collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), used.len(), "type {}", i + 1);
            assert!(used.iter().all(|&(cci, pp, v)| (1..=49).contains(&cci) && pp != 0 && is_color(v as u32)), "type {}", i + 1);
        }
        assert!(uses(0).is_empty() && uses(CCT_NOTEBOOK + 1).is_empty());
    }

    #[test]
    fn a_program_asks_how_many_colours_there_are_and_which() {
        let l = Loader::new_mock();
        assert_eq!(call(&l, false, [HWND_DESKTOP, CCT_PUSHBUTTON, CCF_COUNTCOLORS], &[]).0, 7);
        let (n, all, _) = call(&l, false, [HWND_DESKTOP, CCT_PUSHBUTTON, CCF_ALLCOLORS], &[(0, 0); 7]);
        assert_eq!((n, all[0], all[6]), (7, (CCI_BACKGROUND, SYSCLR_BUTTONMIDDLE as u32), (CCI_BORDERDARK, SYSCLR_BUTTONDARK as u32)));
        assert_eq!(call(&l, false, [HWND_DESKTOP, CCT_PUSHBUTTON, CCF_ALLCOLORS], &[(0, 0); 2]).0, 2, "no more than there is room for");
        let (n, some, _) = call(&l, false, [HWND_DESKTOP, CCT_PUSHBUTTON, 0], &[(CCI_BORDERDEFAULT, 9), (CCI_PAGEBACKGROUND, 9)]);
        assert_eq!((n, some), (2, vec![(CCI_BORDERDEFAULT, SYSCLR_BUTTONDEFAULT as u32), (CCI_PAGEBACKGROUND, CCV_NOTFOUND)]));
    }

    #[test]
    fn a_wrong_argument_changes_nothing() {
        let l = Loader::new_mock();
        minmax_window(&l);
        let good = (CCI_BACKGROUND, 0x00FF_0000);
        for (args, items, error) in [
            ([0xDEAD, CCT_PUSHBUTTON, 0], vec![good], PMERR_INVALID_HWND),
            ([HWND_DESKTOP, CCT_PUSHBUTTON, 2], vec![good], PMERR_INVALID_FLAG),
            ([HWND_DESKTOP, 0, 0], vec![good], PMERR_PARAMETER_OUT_OF_RANGE),
            ([HWND_DESKTOP, 21, 0], vec![good], PMERR_PARAMETER_OUT_OF_RANGE),
            ([HWND_DESKTOP, CCT_PUSHBUTTON, 0], vec![good, (CCI_PAGEBACKGROUND, 0)], PMERR_PARAMETER_OUT_OF_RANGE),
            ([HWND_DESKTOP, CCT_PUSHBUTTON, 0], vec![good, (CCI_FOREGROUND, 0x0100_0000)], PMERR_PARAMETER_OUT_OF_RANGE),
        ] {
            assert_eq!(call(&l, true, args, &items).0, 0, "{args:x?}");
            assert_eq!(last_error(&l), error_id(SEVERITY_ERROR, error), "{args:x?}");
        }
        assert!(l.shared.window_mgr.lock_or_recover().control_colors.global.is_empty());
        assert!(matches!(l.win_set_control_colors(TID, [HWND_DESKTOP, CCT_MENU, 0, 1], GuestPtr::narrow(0)), ApiResult::Normal(0)));
        assert!(matches!(l.win_query_control_colors(TID, [HWND_DESKTOP, CCT_MENU, 0, u32::MAX], GuestPtr::narrow(ITEMS)), ApiResult::Normal(0)));
    }

    #[test]
    fn a_control_is_drawn_in_the_nearest_colour_set() {
        let l = Loader::new_mock();
        let (frame, client) = minmax_window(&l);
        let hmq = l.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        l.shared.window_mgr.lock_or_recover().tid_to_hmq.insert(TID, hmq);
        let button = control(&l, client, "WC_BUTTON", BS_PUSHBUTTON);
        let color = |h| l.shared.window_mgr.lock_or_recover().pres_color(h, PP_BACKGROUNDCOLOR, false);
        assert_eq!(color(button), None, "the control's own default");
        let (ok, _, sent) = call(&l, true, [HWND_DESKTOP, CCT_PUSHBUTTON, 0], &[(CCI_BACKGROUND, 0x11), (CCI_FOREGROUND, CCV_IGNORE)]);
        assert_eq!(ok, 1);
        assert!(sent.contains(&(client, WM_CTLCOLORCHANGE, 0)), "{sent:x?}");
        assert_eq!(color(button), Some(0x11), "the global one");
        assert_eq!(color(frame), None, "of push buttons only");
        assert!(call(&l, true, [HWND_DESKTOP, CCT_PUSHBUTTON, 0], &[(CCI_BACKGROUND, 0x11)]).2.is_empty(), "nothing changed: nothing to tell");
        call(&l, true, [HWND_DESKTOP, CCT_PUSHBUTTON, CCF_APPLICATION], &[(CCI_BACKGROUND, SYSCLR_WINDOW as u32)]);
        assert_eq!(color(button), Some(0x00FF_FFFF), "the application's, a system colour");
        // Its own: a presentation parameter.
        let (_, _, sent) = call(&l, true, [button, CCT_PUSHBUTTON, 0], &[(CCI_BACKGROUND, 0x33), (CCI_FOREGROUND, SYSCLR_WINDOW as u32)]);
        assert!(sent.is_empty(), "no WM_CTLCOLORCHANGE: {sent:x?}");
        assert_eq!(color(button), Some(0x33));
        let query = |h, flags| call(&l, false, [h, CCT_PUSHBUTTON, flags], &[(CCI_BACKGROUND, 0)]).1[0].1;
        assert_eq!([query(button, 0), query(HWND_DESKTOP, CCF_APPLICATION), query(HWND_DESKTOP, 0)], [0x33, SYSCLR_WINDOW as u32, 0x11]);
        assert_eq!(l.shared.window_mgr.lock_or_recover().query_pres_param(button, PP_FOREGROUNDCOLORINDEX, 0, 0).unwrap().1, SYSCLR_WINDOW.to_le_bytes());
        // And back, one after the other.
        call(&l, true, [button, CCT_PUSHBUTTON, 0], &[(CCI_BACKGROUND, CCV_DEFAULT)]);
        assert_eq!(color(button), Some(0x00FF_FFFF));
        l.shared.window_mgr.lock_or_recover().destroy_mq(TID, hmq);
        assert_eq!(l.shared.window_mgr.lock_or_recover().pres_color(button, PP_BACKGROUNDCOLOR, false), Some(0x11), "the thread's go with its queue");
        call(&l, true, [HWND_DESKTOP, CCT_PUSHBUTTON, 0], &[(CCI_BACKGROUND, CCV_DEFAULT)]);
        assert_eq!(color(button), None);
    }

    #[test]
    fn a_field_only_read_and_a_dialog_have_colours_of_their_own() {
        let l = Loader::new_mock();
        let (_, client) = minmax_window(&l);
        let (field, read) = (control(&l, client, "WC_ENTRYFIELD", 0), control(&l, client, "WC_ENTRYFIELD", ES_READONLY));
        call(&l, true, [HWND_DESKTOP, CCT_ENTRYFIELD, 0], &[(CCI_FOREGROUND, 1), (CCI_FOREGROUNDREADONLY, 2)]);
        call(&l, true, [HWND_DESKTOP, CCT_CHECKBOX, 0], &[(CCI_BACKGROUND, 3), (CCI_BACKGROUNDDIALOG, 4)]);
        let wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!([field, read].map(|h| wm.pres_color(h, PP_FOREGROUNDCOLOR, false)), [Some(1), Some(2)]);
        drop(wm);
        let check = control(&l, client, "WC_BUTTON", BS_AUTOCHECKBOX);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.pres_color(check, PP_BACKGROUNDCOLOR, false), Some(3));
        let dialog = wm.create_window(WindowManager::DIALOG_CLASS.into(), HWND_DESKTOP, 0);
        wm.get_window_mut(check).unwrap().parent = dialog;
        assert_eq!(wm.pres_color(check, PP_BACKGROUNDCOLOR, false), Some(4));
        assert_eq!([dialog, check, field, client].map(|h| wm.control_type(h)), [CCT_FRAME, CCT_CHECKBOX, CCT_ENTRYFIELD, 0]);
    }

    #[test]
    fn another_programs_change_is_taken_and_told_once() {
        let l = Loader::new_mock();
        let (_, client) = minmax_window(&l);
        let button = control(&l, client, "WC_BUTTON", BS_PUSHBUTTON);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.take_control_colors(false, &[(CCT_PUSHBUTTON, CCI_BACKGROUND, 7), (CCT_PUSHBUTTON, 999, 7), (99, 1, 7), (CCT_MENU, CCI_FOREGROUND, 0x0200_0000)]);
        assert_eq!(wm.pres_color(button, PP_BACKGROUNDCOLOR, false), Some(7));
        assert_eq!(listed(&wm.control_colors.global), [(CCT_PUSHBUTTON, CCI_BACKGROUND, 7)], "what is no colour is left out");
        let waiting = |wm: &WindowManager| {
            let mq = wm.msg_queues[&wm.find_hmq_for_hwnd(client).unwrap()].lock_or_recover();
            mq.messages.iter().filter(|m| m.hwnd == client && m.msg == WM_CTLCOLORCHANGE).count()
        };
        assert_eq!(waiting(&wm), 1);
        wm.take_control_colors(false, &[(CCT_PUSHBUTTON, CCI_BACKGROUND, 7)]);
        assert_eq!(waiting(&wm), 1, "the same ones");
    }

    #[test]
    fn a_window_takes_the_colours_that_hold_for_it() {
        let l = Loader::new_mock();
        let (_, client) = minmax_window(&l);
        let (field, read) = (control(&l, client, "WC_ENTRYFIELD", 0), control(&l, client, "WC_ENTRYFIELD", ES_READONLY));
        let both = [(CCI_FOREGROUND, 1), (CCI_FOREGROUNDREADONLY, 2)];
        for h in [field, read] { assert_eq!(call(&l, true, [h, CCT_ENTRYFIELD, 0], &both).0, 1); }
        let color = |h| l.shared.window_mgr.lock_or_recover().pres_color(h, PP_FOREGROUNDCOLOR, false);
        assert_eq!([field, read].map(color), [Some(1), Some(2)]);
        let default = |cci| uses(CCT_ENTRYFIELD).iter().find(|u| u.0 == cci).unwrap().2 as u32;
        let asked = call(&l, false, [field, CCT_ENTRYFIELD, 0], &both).1;
        assert_eq!(asked, [(CCI_FOREGROUND, 1), (CCI_FOREGROUNDREADONLY, default(CCI_FOREGROUNDREADONLY))]);
        call(&l, true, [field, CCT_ENTRYFIELD, 0], &[(CCI_FOREGROUNDREADONLY, CCV_DEFAULT)]);
        assert_eq!(color(field), Some(1), "the other's default takes nothing away");
        // A system colour where the parameter has no form for one.
        let button = control(&l, client, "WC_BUTTON", BS_PUSHBUTTON);
        assert!(index_attr(PP_BORDERDEFAULTCOLOR).is_none());
        let border = || l.shared.window_mgr.lock_or_recover().pres_color(button, PP_BORDERDEFAULTCOLOR, false);
        call(&l, true, [button, CCT_PUSHBUTTON, 0], &[(CCI_BORDERDEFAULT, SYSCLR_WINDOW as u32)]);
        assert_eq!(border(), Some(0x00FF_FFFF));
        call(&l, true, [button, CCT_PUSHBUTTON, 0], &[(CCI_BORDERDEFAULT, CLEAR as u32)]);
        assert_eq!(border(), None, "nothing drawn");
    }

    #[test]
    fn two_programs_that_change_at_once_end_alike() {
        let l = Loader::new_mock();
        let (tx, rx) = crate::gui::create_gui_channel();
        minmax_window(&l);
        l.shared.window_mgr.lock_or_recover().gui_tx = Some(tx);
        let set = |v| call(&l, true, [HWND_DESKTOP, CCT_PUSHBUTTON, 0], &[(CCI_BACKGROUND, 9), (CCI_BACKGROUND, v)]);
        let take = |answers, v| l.shared.window_mgr.lock_or_recover().take_control_colors(answers, &[(CCT_PUSHBUTTON, CCI_BACKGROUND, v)]);
        let now = || listed(&l.shared.window_mgr.lock_or_recover().control_colors.global)[0].2;
        set(1);
        set(2);
        let sent = rx.try_iter().filter(|m| matches!(m, crate::gui::GUIMessage::ControlColors(c) if c.len() == 1)).count();
        assert_eq!(sent, 2, "each colour once");
        // Another's 7 came in between; then another's 8 after both.
        take(true, 1);
        take(false, 7);
        assert_eq!(now(), 2, "older than the change on its way");
        take(true, 2);
        take(false, 8);
        assert_eq!(now(), 8);
        set(3);
        take(false, 8);
        l.shared.window_mgr.lock_or_recover().control_colors_kept();
        take(false, 8);
        assert_eq!(now(), 8, "a change that was not sent is not waited for");
    }
}
