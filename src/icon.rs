use std::time::SystemTime;

use objc2::rc::Retained;
use objc2_app_kit::NSImage;

use crate::model::Row;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Bar(u8),
    Stub,
    Dot,
    Ring,
}

pub fn slots(_rows: &[Row], _now: SystemTime) -> Vec<Slot> {
    todo!()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Track,
    Fill,
    Stub,
    Dot,
    Ring,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub alpha: f64,
    pub stroke: f64,
}

pub struct Layout {
    pub width: f64,
    pub height: f64,
    pub shapes: Vec<Shape>,
}

pub fn layout(_slots: &[Slot]) -> Layout {
    todo!()
}

pub fn image(_slots: &[Slot]) -> Retained<NSImage> {
    todo!()
}
