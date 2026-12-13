use std::path::PathBuf;
use std::time::SystemTime;

use crate::model::{ProbeError, Reading, Row, Vendor};

pub enum Trigger {
    Launch,
    Timer,
    MenuOpened,
    Manual,
    Wake,
}

pub fn should_refresh(
    _t: Trigger,
    _running: bool,
    _last_finished: Option<SystemTime>,
    _now: SystemTime,
) -> bool {
    todo!()
}

pub enum Event {
    Detected(Vec<Vendor>),
    Started(Vendor),
    Finished(Vendor, Result<Reading, ProbeError>),
    Done(SystemTime),
}

pub struct Refresher;

impl Refresher {
    pub fn new(_home: PathBuf) -> Self {
        todo!()
    }

    pub fn with_search(_home: PathBuf, _search: Vec<PathBuf>) -> Self {
        todo!()
    }

    pub fn run_once(&mut self, _trigger: Trigger, _emit: &mut dyn FnMut(Event)) {
        todo!()
    }
}

pub fn apply(_rows: &mut Vec<Row>, _event: &Event) {
    todo!()
}
