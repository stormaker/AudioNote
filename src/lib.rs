#[derive(Debug, PartialEq, Eq)]
pub enum AppScope {
    Only(u32),
}

pub fn resolve_app(pid: i32, processes: &[(i32, u32)]) -> Option<AppScope> {
    processes
        .iter()
        .find(|&&(candidate, object)| pid > 0 && pid == candidate && object != 0)
        .map(|&(_, object)| AppScope::Only(object))
}

#[derive(Default)]
pub struct SessionGate {
    active: Option<u64>,
    last_id: Option<u64>,
}

impl SessionGate {
    pub fn begin(&mut self, id: u64) -> bool {
        if self.active.is_some() || self.last_id.is_some_and(|last| id <= last) {
            return false;
        }
        self.active = Some(id);
        self.last_id = Some(id);
        true
    }

    pub fn finish(&mut self, id: u64) -> bool {
        if self.active != Some(id) {
            return false;
        }
        self.active = None;
        true
    }
}

#[cfg(target_os = "macos")]
pub mod export;

pub mod mix;
