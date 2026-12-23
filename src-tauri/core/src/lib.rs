//! Platform-independent rules for Flash. Everything here can be tested
//! without a desktop: command parsing, action validation, when to ask first,
//! and the request formats of each AI service.

pub mod agent;
pub mod chatgpt;
pub mod commands;
pub mod connection;
pub mod cost;
pub mod focus;
pub mod options;
pub mod picture;
pub mod presets;
pub mod providers;
pub mod review;
pub mod speech;
pub mod taps;
