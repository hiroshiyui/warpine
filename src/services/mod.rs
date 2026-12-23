// SPDX-License-Identifier: GPL-3.0-or-later

//! The service manager (ADR-0186): service files (`svc.rs`), the order
//! services start in and their restarts (`plan.rs`), the session's manager
//! process (`manager.rs`, `warpine --services`) and its record of what it
//! runs, for the one after it (`record.rs`).

pub(crate) use crate::wap::manifest;

pub mod manager;
pub mod plan;
pub mod record;
pub mod svc;
