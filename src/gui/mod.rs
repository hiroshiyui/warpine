// SPDX-License-Identifier: GPL-3.0-or-later

// The SDL front end uses only the safe sdl3-rs API (doc/TODOs.md, SDL3
// migration): no `unsafe` anywhere in the GUI.
#![forbid(unsafe_code)]

pub mod face;
pub mod font;
pub mod fontconfig_conf;
pub mod host_fonts;
pub mod sfnt_names;
pub mod glyph_transform;
pub mod damage;
pub mod shadow;
pub mod effects;
pub mod window_effects;
pub mod menu_fade;
pub mod motion;
pub mod contrast;
pub mod region;
pub mod frame_stats;
pub mod pacing;
pub mod scale;
pub mod icon_library;
pub mod gui_script;
pub mod message;
pub mod pointer;
pub mod renderer;
pub mod surface;
pub mod page_record;
pub mod canvas;
pub mod assets;
pub mod clicks;
pub mod gestures;
pub mod typing;
pub mod touch;
pub mod audio;
pub mod audio_capture;
pub mod audio_record;
pub mod headless;
pub mod sdl_renderer;
pub mod desktop_server;
pub mod desktop_events;
pub mod text_cells;
pub mod vio_window;
pub mod vio_keys;
pub mod vio_view;
pub mod popup_menu;
pub mod preedit;
pub mod system_menu;
pub mod frame_track;
pub mod cursor;

pub use message::{GUIMessage, GUISender, GUIReceiver, GuiWake, create_gui_channel};
pub use renderer::{PmRenderer, run_pm_loop};
pub use surface::{DrawOp, Mix, SharedSurface, Surface};
pub use font::{CjkRegion, FontSpec, FontFamily};
pub use headless::HeadlessRenderer;
pub use sdl_renderer::{SdlRenderer, push_msg, sdl_scancode_to_os2, sdl_keycode_to_vk};
pub use text_cells::{CGA_PALETTE, VgaTextBuffer, get_glyph_for_char};
