use std::time::{Duration, Instant};

const DISPLAY_TIME: Duration = Duration::from_secs(5);
const MAX_VISIBLE: usize = 3;

struct Message {
    text: String,
    sync: bool,
    remaining: Duration,
    visible_since: Option<Instant>,
}

/// Oldest at the top, newest at the bottom. There is no waiting queue.
#[derive(Default)]
pub struct Notifications {
    messages: Vec<Message>,
}

impl Notifications {
    pub fn status(&mut self, text: impl Into<String>) {
        self.push(text.into(), false);
    }

    pub fn warning(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.messages.iter().any(|message| message.text == text) {
            self.push(text, false);
        }
    }

    /// A manual retry supersedes the previous result, including a failure.
    pub fn sync(&mut self, text: impl Into<String>) {
        self.clear_sync();
        self.push(text.into(), true);
    }

    pub fn clear_sync(&mut self) {
        self.messages.retain(|message| !message.sync);
    }

    fn push(&mut self, text: String, sync: bool) {
        self.messages.retain(|message| message.text != text);
        if self.messages.len() == MAX_VISIBLE {
            self.messages.remove(0);
        }
        self.messages.push(Message {
            text,
            sync,
            remaining: DISPLAY_TIME,
            visible_since: None,
        });
    }

    /// Only time spent on screen counts. The oldest message expires first.
    pub fn visible_for(
        &mut self,
        now: Instant,
    ) -> Option<(impl DoubleEndedIterator<Item = &str>, Duration)> {
        self.pause(now);
        let remaining = self.messages.first()?.remaining;
        for message in &mut self.messages {
            message.visible_since = Some(now);
        }
        Some((self.messages.iter().map(|m| m.text.as_str()), remaining))
    }

    pub fn pause(&mut self, now: Instant) {
        self.messages.retain_mut(|message| {
            if let Some(since) = message.visible_since.take() {
                message.remaining = message
                    .remaining
                    .saturating_sub(now.saturating_duration_since(since));
            }
            !message.remaining.is_zero()
        });
    }

    #[cfg(test)]
    pub fn visible(&mut self, now: Instant) -> Vec<&str> {
        self.visible_for(now)
            .map(|(messages, _)| messages.collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_start_when_painted_and_expire_independently() {
        let mut notifications = Notifications::default();
        notifications.status("Copied");
        let first = Instant::now() + Duration::from_secs(60);
        assert_eq!(notifications.visible(first), ["Copied"]);
        notifications.status("Saved");
        let second = first + Duration::from_secs(2);
        assert_eq!(notifications.visible(second), ["Copied", "Saved"]);
        assert_eq!(
            notifications.visible(first + Duration::from_secs(5)),
            ["Saved"]
        );
        assert!(
            notifications
                .visible(second + Duration::from_secs(5))
                .is_empty()
        );
    }

    #[test]
    fn new_messages_evict_only_the_oldest_regardless_of_warning_or_status() {
        let now = Instant::now();
        let mut notifications = Notifications::default();
        notifications.warning("First");
        notifications.status("Copied");
        notifications.warning("Time changed");
        assert_eq!(
            notifications.visible(now),
            ["First", "Copied", "Time changed"]
        );
        notifications.status("Saved");
        assert_eq!(
            notifications.visible(now),
            ["Copied", "Time changed", "Saved"]
        );
        notifications.warning("Last");
        assert_eq!(
            notifications.visible(now),
            ["Time changed", "Saved", "Last"]
        );
        assert!(
            notifications
                .visible(now + Duration::from_secs(5))
                .is_empty()
        );
    }

    #[test]
    fn hiding_pauses_all_visible_warnings() {
        let now = Instant::now();
        let mut notifications = Notifications::default();
        notifications.warning("First");
        notifications.warning("Second");
        assert_eq!(notifications.visible(now), ["First", "Second"]);
        notifications.pause(now + Duration::from_secs(2));
        notifications.pause(now + Duration::from_secs(60));
        let resumed = now + Duration::from_secs(120);
        assert_eq!(notifications.visible(resumed), ["First", "Second"]);
        assert_eq!(
            notifications.visible(resumed + Duration::from_millis(2999)),
            ["First", "Second"]
        );
        assert!(
            notifications
                .visible(resumed + Duration::from_secs(3))
                .is_empty()
        );
    }

    #[test]
    fn hiding_pauses_status_and_sync_updates_only_replace_sync() {
        let now = Instant::now();
        let mut notifications = Notifications::default();
        notifications.sync("Failed");
        notifications.status("Saved");
        assert_eq!(notifications.visible(now), ["Failed", "Saved"]);
        notifications.pause(now + Duration::from_secs(1));
        let resumed = now + Duration::from_secs(60);
        assert_eq!(notifications.visible(resumed), ["Failed", "Saved"]);
        notifications.sync("Syncing");
        assert_eq!(notifications.visible(resumed), ["Saved", "Syncing"]);
        notifications.clear_sync();
        assert_eq!(notifications.visible(resumed), ["Saved"]);
        notifications.sync("Synced");
        assert_eq!(
            notifications.visible(resumed + Duration::from_millis(3999)),
            ["Saved", "Synced"]
        );
        assert_eq!(
            notifications.visible(resumed + Duration::from_secs(4)),
            ["Synced"]
        );
    }

    #[test]
    fn duplicate_warnings_do_not_extend_time_and_can_recur_after_completion() {
        let now = Instant::now();
        let mut notifications = Notifications::default();
        notifications.warning("First");
        notifications.warning("Second");
        notifications.warning("First");
        notifications.warning("Second");
        assert_eq!(notifications.visible(now), ["First", "Second"]);
        assert_eq!(
            notifications.visible(now + Duration::from_secs(4)),
            ["First", "Second"]
        );
        notifications.warning("First");
        assert!(
            notifications
                .visible(now + Duration::from_secs(5))
                .is_empty()
        );
        notifications.warning("First");
        assert_eq!(
            notifications.visible(now + Duration::from_secs(10)),
            ["First"]
        );
        assert!(
            notifications
                .visible(now + Duration::from_secs(15))
                .is_empty()
        );
    }
}
