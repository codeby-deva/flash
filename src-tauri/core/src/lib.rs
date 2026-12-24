//! Platform-independent rules for Flash. Everything here can be tested
//! without a desktop: command parsing, action validation, when to ask first,
//! and the request formats of each AI service.

pub mod agent;
pub mod asks;
pub mod chatgpt;
pub mod commands;
pub mod connection;
pub mod controls;
pub mod cost;
pub mod flows;
pub mod focus;
pub mod history;
pub mod names;
pub mod options;
pub mod page;
pub mod picture;
pub mod pointer;
pub mod presets;
pub mod providers;
pub mod review;
pub mod secrets;
pub mod spanish;
pub mod speech;
pub mod stream;
pub mod taps;
pub mod told;
pub mod words;
