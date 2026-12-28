#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleEvent {
    Online,
    Offline,
    Visible,
    Hidden,
    LeaderAcquired,
    LeaderLost,
    Suspending { deadline_ms: u64 },
    Resumed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LifecycleState {
    online: bool,
    visible: bool,
    leader: bool,
    suspending: bool,
    deadline_ms: u64,
}

impl Default for LifecycleState {
    fn default() -> Self {
        Self::new()
    }
}

impl LifecycleState {
    pub const fn new() -> Self {
        Self {
            online: false,
            visible: false,
            leader: false,
            suspending: false,
            deadline_ms: 0,
        }
    }

    pub const fn online(self) -> bool {
        self.online
    }

    pub const fn visible(self) -> bool {
        self.visible
    }

    pub const fn leader(self) -> bool {
        self.leader
    }

    pub const fn suspending(self) -> bool {
        self.suspending
    }

    pub const fn deadline_ms(self) -> u64 {
        self.deadline_ms
    }

    pub fn apply(&mut self, event: LifecycleEvent) {
        match event {
            LifecycleEvent::Online => self.online = true,
            LifecycleEvent::Offline => self.online = false,
            LifecycleEvent::Visible => self.visible = true,
            LifecycleEvent::Hidden => self.visible = false,
            LifecycleEvent::LeaderAcquired => self.leader = true,
            LifecycleEvent::LeaderLost => self.leader = false,
            LifecycleEvent::Suspending { deadline_ms } => {
                self.suspending = true;
                self.deadline_ms = deadline_ms;
            }
            LifecycleEvent::Resumed => {
                self.suspending = false;
                self.deadline_ms = 0;
            }
        }
    }
}
