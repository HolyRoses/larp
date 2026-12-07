//! The title's vibration effects for the sole SDL pad with trigger rumble.

use std::sync::{LazyLock, Mutex};

use super::ps5_trigger::Trigger;

pub(super) fn enabled() -> bool {
    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| super::playstation::env_flag("LARP_XBOX_TRIGGER_EFFECTS"));
    *ENABLED
}

pub(super) static EFFECTS: Mutex<Effects> = Mutex::new(Effects {
    pad: None,
    effects: [None; 2],
    logged: [false; 2],
});

pub(super) struct Effects {
    pad: Option<u32>,
    effects: [Option<Trigger>; 2],
    logged: [bool; 2],
}

impl Effects {
    pub(super) fn pad(&self) -> Option<u32> {
        self.pad
    }

    pub(super) fn select(&mut self, pad: Option<u32>) {
        if self.pad != pad {
            self.pad = pad;
            self.effects = [None; 2];
        }
    }

    pub(super) fn capture(&mut self, id: u32, side: usize, effect: Trigger) {
        if self.pad != Some(id) {
            return;
        }
        // Off and resistance replace any previous vibration on this trigger.
        self.effects[side] = match effect {
            Trigger::Vibration {
                amplitude,
                frequency,
                ..
            } if amplitude != 0 && frequency != 0 => Some(effect),
            Trigger::MultiVibration {
                frequency,
                amplitudes,
            } if frequency != 0 && amplitudes != [0; 10] => Some(effect),
            _ => None,
        };
        if self.effects[side].is_some() && !self.logged[side] {
            self.logged[side] = true;
            let trigger = ["LT", "RT"][side];
            tracing::info!(
                trigger,
                ?effect,
                "Xbox Impulse Triggers: first vibration effect"
            );
        }
    }

    pub(super) fn levels(&self, axes: [i16; 2]) -> [u16; 2] {
        std::array::from_fn(|side| {
            let zone = (i32::from(axes[side].max(0)) * 10 / i32::from(i16::MAX)).min(9) as usize;
            let amplitude = match self.effects[side] {
                Some(Trigger::Vibration {
                    position,
                    amplitude,
                    ..
                }) if zone >= usize::from(position.min(9)) => amplitude,
                Some(Trigger::MultiVibration { amplitudes, .. }) => amplitudes[zone],
                _ => 0,
            };
            (u32::from(amplitude.min(8)) * u32::from(u16::MAX) / 8) as u16
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibration_follows_each_axis_and_clears_on_off_or_pad_change() {
        let mut effects = Effects {
            pad: None,
            effects: [None; 2],
            logged: [false; 2],
        };
        let vibration = Trigger::Vibration {
            position: 4,
            amplitude: 8,
            frequency: 30,
        };
        let multi = Trigger::MultiVibration {
            frequency: 45,
            amplitudes: [0, 0, 0, 0, 0, 4, 0, 0, 0, 8],
        };

        effects.select(Some(10));
        effects.capture(10, 0, vibration);
        effects.capture(10, 1, multi);
        assert_eq!(effects.levels([13106, 16384]), [0, u16::MAX / 2]);
        assert_eq!(effects.levels([13107, i16::MAX]), [u16::MAX; 2]);
        assert_eq!(effects.levels([13107, 19661]), [u16::MAX, 0]);

        effects.capture(10, 0, Trigger::Off);
        assert_eq!(effects.levels([i16::MAX; 2]), [0, u16::MAX]);
        effects.capture(
            10,
            1,
            Trigger::Feedback {
                position: 0,
                strength: 8,
            },
        );
        assert_eq!(effects.levels([i16::MAX; 2]), [0; 2]);

        effects.capture(10, 0, vibration);
        effects.select(None);
        effects.select(Some(11));
        effects.capture(10, 0, vibration);
        assert_eq!(effects.levels([i16::MAX; 2]), [0; 2]);
    }

    #[test]
    fn zero_frequency_is_silent() {
        let mut effects = Effects {
            pad: Some(10),
            effects: [None; 2],
            logged: [false; 2],
        };
        effects.capture(
            10,
            0,
            Trigger::Vibration {
                position: 0,
                amplitude: 8,
                frequency: 0,
            },
        );
        effects.capture(
            10,
            1,
            Trigger::MultiVibration {
                frequency: 0,
                amplitudes: [8; 10],
            },
        );
        assert_eq!(effects.levels([i16::MAX; 2]), [0; 2]);
    }
}
