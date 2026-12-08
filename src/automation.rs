//! Ramps: a line's setting moving from one value to another over bars of a section.
//!
//! ```text
//! section build
//!   pad   w{Am} | w{F} | w{C} | w{G} |
//!   hihat "x.x.x.x.x.x.x.x."
//!   ramp pad lowpass 400 to 8000          // across the whole section
//!   ramp hihat volume 0 to 1 bars 1-2     // fades in over bars 1 and 2, then holds
//! end
//! ```
//!
//! A ramped setting holds its first value until its first ramp starts and its last value
//! after its last ramp ends; between two ramps it holds the earlier one's end. In that
//! section the ramp replaces what the line sets (`pad lowpass 900 ...` plays the ramp's
//! values instead). Filter frequencies move evenly in pitch, volume evenly in loudness,
//! the rest in a straight line.
//!
//! The offline render and the real-time player both read a ramp from here, by time from
//! the start of the line, so they play it the same.

use crate::music::Routing;

/// What a ramp moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Setting {
    Volume,
    Pan,
    Reverb,
    Delay,
    LowPass,
    HighPass,
    Drive,
    Crush,
}

impl Setting {
    pub const ALL: [Setting; 8] = [
        Setting::Volume,
        Setting::Pan,
        Setting::Reverb,
        Setting::Delay,
        Setting::LowPass,
        Setting::HighPass,
        Setting::Drive,
        Setting::Crush,
    ];

    pub fn parse(word: &str) -> Option<Setting> {
        Setting::ALL.into_iter().find(|s| s.name() == word)
    }

    pub fn name(self) -> &'static str {
        match self {
            Setting::Volume => "volume",
            Setting::Pan => "pan",
            Setting::Reverb => "reverb",
            Setting::Delay => "delay",
            Setting::LowPass => "lowpass",
            Setting::HighPass => "highpass",
            Setting::Drive => "drive",
            Setting::Crush => "crush",
        }
    }

    /// The number the bytecode carries.
    pub fn code(self) -> f64 {
        Setting::ALL.iter().position(|s| *s == self).unwrap_or(0) as f64
    }

    pub fn from_code(code: f64) -> Setting {
        Setting::ALL.get(code.max(0.0).round() as usize).copied().unwrap_or(Setting::Volume)
    }

    /// The values it takes (as the line setting of the same name does).
    pub fn range(self) -> (f64, f64) {
        match self {
            Setting::Volume => (0.0, 2.0),
            Setting::Pan => (-1.0, 1.0),
            Setting::LowPass | Setting::HighPass => (20.0, 20_000.0),
            Setting::Reverb | Setting::Delay | Setting::Drive | Setting::Crush => (0.0, 1.0),
        }
    }

    /// An example for messages: `ramp pad lowpass 400 to 8000`.
    pub fn example(self) -> &'static str {
        match self {
            Setting::Volume => "volume 0 to 1",
            Setting::Pan => "pan -0.8 to 0.8",
            Setting::Reverb => "reverb 0.1 to 0.6",
            Setting::Delay => "delay 0 to 0.4",
            Setting::LowPass => "lowpass 400 to 8000",
            Setting::HighPass => "highpass 20 to 2000",
            Setting::Drive => "drive 0 to 0.7",
            Setting::Crush => "crush 0 to 0.6",
        }
    }

    /// Where `u` (0 to 1) of the way from `from` to `to` lands: frequencies evenly in pitch,
    /// volume evenly in loudness (a fade from or to silence eases in and out of it), the
    /// rest in a straight line.
    pub fn between(self, from: f32, to: f32, u: f64) -> f32 {
        let u = u.clamp(0.0, 1.0);
        let (a, b) = (from as f64, to as f64);
        let value = match self {
            Setting::LowPass | Setting::HighPass => {
                let (a, b) = (a.max(1.0), b.max(1.0));
                a * (b / a).powf(u)
            }
            Setting::Volume if a > 0.0 && b > 0.0 => a * (b / a).powf(u),
            Setting::Volume if a <= 0.0 => b * u * u,
            Setting::Volume => a * (1.0 - u) * (1.0 - u),
            _ => a + (b - a) * u,
        };
        value as f32
    }
}

/// A ramp as written in a section: `ramp pad lowpass 400 to 8000 bars 5-8`.
#[derive(Debug, Clone, PartialEq)]
pub struct RampSpec {
    /// The line it moves: an instrument line's name (`pad`) or a drum's (`hihat`).
    pub track: String,
    pub setting: Setting,
    pub from: f32,
    pub to: f32,
    /// The bars it runs over, from the start of the first (0-based) to the end of the
    /// last; None for the whole section.
    pub bars: Option<(f64, f64)>,
    /// Where it is written.
    pub line: u64,
}

/// Part of a setting's course: from `from` at `start` to `to` at `end` (seconds).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Segment {
    start: f64,
    end: f64,
    from: f32,
    to: f32,
}

/// One setting's course through one pass of a section.
#[derive(Debug, Clone, PartialEq)]
pub struct Course {
    pub setting: Setting,
    /// In time order, not overlapping.
    segments: Vec<Segment>,
}

impl Course {
    /// The value `seconds` after the line's start.
    pub fn at(&self, seconds: f64) -> f32 {
        let Some(first) = self.segments.first() else { return 0.0 };
        // The last segment that has started (or the first, before any has).
        let k = self.segments.partition_point(|s| s.start <= seconds);
        let segment = if k == 0 { first } else { &self.segments[k - 1] };
        if seconds <= segment.start {
            return segment.from;
        }
        if seconds >= segment.end {
            return segment.to;
        }
        let u = (seconds - segment.start) / (segment.end - segment.start).max(1e-9);
        self.setting.between(segment.from, segment.to, u)
    }

    /// The highest value it reaches.
    pub fn most(&self) -> f32 {
        self.segments.iter().map(|s| s.from.max(s.to)).fold(f32::MIN, f32::max)
    }
}

/// Every ramped setting of one line in one pass of its section, in seconds from the
/// start of that pass.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Automation {
    pub courses: Vec<Course>,
}

impl Automation {
    /// The ramps of `track` among `specs`, for a section of `bars` bars of `bar_seconds`.
    /// None when the track has none.
    pub fn of(specs: &[RampSpec], track: &str, bar_seconds: f64, bars: usize) -> Option<Automation> {
        let mut courses: Vec<Course> = Vec::new();
        for spec in specs.iter().filter(|s| s.track == track) {
            let (first, last) = spec.bars.unwrap_or((0.0, bars as f64));
            let segment = Segment { start: first * bar_seconds, end: last * bar_seconds, from: spec.from, to: spec.to };
            match courses.iter_mut().find(|c| c.setting == spec.setting) {
                Some(course) => course.segments.push(segment),
                None => courses.push(Course { setting: spec.setting, segments: vec![segment] }),
            }
        }
        for course in &mut courses {
            course.segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        (!courses.is_empty()).then_some(Automation { courses })
    }

    pub fn get(&self, setting: Setting) -> Option<&Course> {
        self.courses.iter().find(|c| c.setting == setting)
    }

    /// The value of `setting` at `seconds`, if it is ramped.
    pub fn at(&self, setting: Setting, seconds: f64) -> Option<f32> {
        self.get(setting).map(|c| c.at(seconds))
    }

    /// Whether it moves the line's place or sends (read while mixing, not baked in).
    pub fn places(&self) -> bool {
        self.courses.iter().any(|c| matches!(c.setting, Setting::Pan | Setting::Reverb | Setting::Delay))
    }

    /// The line's place and sends at `seconds`: (left, right, to the hall, to the echo).
    /// `left`, `right` and `sends` are what the line has without its ramps; sends are on
    /// the hall's scale (see [`Routing::reverb_gain`]).
    pub fn placement(&self, seconds: f64, left: f32, right: f32, sends: (f32, f32), routing: &Routing) -> (f32, f32, f32, f32) {
        let (left, right) = match self.at(Setting::Pan, seconds) {
            Some(pan) => crate::music::pan_gains(pan),
            None => (left, right),
        };
        let hall = match self.at(Setting::Reverb, seconds) {
            Some(r) if routing.custom => routing.reverb_gain(crate::effects::Sends { reverb: Some(r), delay: 0.0 }),
            Some(_) => 0.0,
            None => sends.0,
        };
        let echo = match self.at(Setting::Delay, seconds) {
            Some(d) if routing.echo_beat.is_some() => d,
            Some(_) => 0.0,
            None => sends.1,
        };
        (left, right, hall, echo)
    }
}

/// A value the game sets while the music plays, from 0 to 1: `param danger` (starting at 0)
/// or `param danger 0.3`.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    /// Where it starts, and where it stays until the game sets it.
    pub default: f32,
}

/// What a parameter moves: the whole mix, or one intensity layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlTarget {
    Mix,
    Layer(u8),
}

/// A ramp that follows a parameter instead of time:
/// `ramp mix lowpass 20000 to 600 with underwater`, `ramp layer 2 volume 0 to 1 with danger`.
/// At the parameter's 0 the setting is `from`, at its 1 `to`.
#[derive(Debug, Clone, PartialEq)]
pub struct Control {
    pub param: String,
    pub target: ControlTarget,
    pub setting: Setting,
    pub from: f32,
    pub to: f32,
    /// Where it is written.
    pub line: u64,
}

impl Control {
    /// What a song.json carries for it.
    pub fn to_json(&self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "param": self.param,
            "target": match self.target { ControlTarget::Mix => "mix", ControlTarget::Layer(_) => "layer" },
            "setting": self.setting.name(),
            "from": self.from,
            "to": self.to,
        });
        if let ControlTarget::Layer(layer) = self.target {
            value["layer"] = layer.into();
        }
        value
    }

    /// Read back from a song.json (None if it is not one salt writes).
    pub fn from_json(value: &serde_json::Value) -> Option<Control> {
        let setting = Setting::parse(value["setting"].as_str()?)?;
        let target = match value["target"].as_str()? {
            "mix" if matches!(setting, Setting::Volume | Setting::LowPass | Setting::HighPass) => ControlTarget::Mix,
            "layer" if setting == Setting::Volume => ControlTarget::Layer(value["layer"].as_u64().filter(|l| *l <= 9)? as u8),
            _ => return None,
        };
        let (low, high) = setting.range();
        let number = |v: &serde_json::Value| v.as_f64().filter(|x| x.is_finite()).map(|x| x.clamp(low, high) as f32);
        Some(Control {
            param: value["param"].as_str().filter(|p| !p.is_empty() && p.len() <= 64)?.to_string(),
            target,
            setting,
            from: number(&value["from"])?,
            to: number(&value["to"])?,
            line: 0,
        })
    }
}

/// How the mix sounds at some values of the parameters: its volume and filters, and each
/// layer's volume.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixState {
    pub volume: f32,
    /// None: no low-pass (no control moves one).
    pub lowpass: Option<f32>,
    pub highpass: Option<f32>,
    pub layers: [f32; 10],
}

impl Default for MixState {
    fn default() -> Self {
        MixState { volume: 1.0, lowpass: None, highpass: None, layers: [1.0; 10] }
    }
}

impl MixState {
    /// The mix that `controls` make with each parameter at `value(name)` (0 to 1). Two
    /// controls on one volume multiply; on one filter, the one that cuts more wins.
    pub fn of(controls: &[Control], value: impl Fn(&str) -> f32) -> MixState {
        let mut mix = MixState::default();
        for c in controls {
            let v = c.setting.between(c.from, c.to, value(&c.param).clamp(0.0, 1.0) as f64);
            match (c.target, c.setting) {
                (ControlTarget::Mix, Setting::Volume) => mix.volume *= v,
                (ControlTarget::Mix, Setting::LowPass) => mix.lowpass = Some(mix.lowpass.map_or(v, |l| l.min(v))),
                (ControlTarget::Mix, Setting::HighPass) => mix.highpass = Some(mix.highpass.map_or(v, |h| h.max(v))),
                (ControlTarget::Layer(layer), Setting::Volume) => mix.layers[(layer as usize).min(9)] *= v,
                _ => {}
            }
        }
        mix
    }

    /// Whether it changes nothing.
    pub fn is_plain(&self) -> bool {
        *self == MixState::default()
    }
}

/// A parameter on its way to the value the game asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glide {
    pub value: f32,
    pub target: f32,
    /// Change per second.
    pub rate: f32,
}

impl Glide {
    /// From `from`, to `target` over `seconds` (at least 20 ms, so a jump does not click).
    pub fn new(from: f32, target: f32, seconds: f32) -> Glide {
        let target = target.clamp(0.0, 1.0);
        let seconds = if seconds.is_finite() { seconds.max(0.02) } else { 0.02 };
        Glide { value: from, target, rate: (target - from).abs() / seconds }
    }

    /// `seconds` later.
    pub fn advance(&mut self, seconds: f32) {
        let step = self.rate * seconds;
        self.value = if self.value < self.target { (self.value + step).min(self.target) } else { (self.value - step).max(self.target) };
    }
}

/// The parameters' values as a player has them: what the game set (gliding), or else each
/// one's default.
#[derive(Debug, Clone, Default)]
pub struct ParamValues {
    set: std::collections::HashMap<String, Glide>,
}

impl ParamValues {
    /// The game asks for `value` over `seconds`; it glides from where it is (its default in
    /// `params` if it has not been set).
    pub fn set(&mut self, name: &str, value: f32, seconds: f32, params: &[Param]) {
        let from = self.value(name, params);
        self.set.insert(name.to_string(), Glide::new(from, value, seconds));
    }

    pub fn value(&self, name: &str, params: &[Param]) -> f32 {
        match self.set.get(name) {
            Some(glide) => glide.value,
            None => params.iter().find(|p| p.name == name).map_or(0.0, |p| p.default),
        }
    }

    /// What the game last asked for (where the glide is going), if it has set it.
    pub fn target(&self, name: &str) -> Option<f32> {
        self.set.get(name).map(|g| g.target)
    }

    /// Move every glide `seconds` on.
    pub fn advance(&mut self, seconds: f32) {
        for glide in self.set.values_mut() {
            glide.advance(seconds);
        }
    }

    /// The mix `controls` make now.
    pub fn mix(&self, controls: &[Control], params: &[Param]) -> MixState {
        MixState::of(controls, |name| self.value(name, params))
    }

    /// Each parameter set so far, and where it is.
    pub fn values(&self) -> Vec<(String, f32)> {
        let mut values: Vec<(String, f32)> = self.set.iter().map(|(k, g)| (k.clone(), g.value)).collect();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(setting: Setting, from: f32, to: f32, bars: Option<(f64, f64)>) -> RampSpec {
        RampSpec { track: "pad".into(), setting, from, to, bars, line: 1 }
    }

    #[test]
    fn a_ramp_holds_before_and_after_and_moves_between() {
        let specs = [spec(Setting::Pan, -1.0, 1.0, Some((1.0, 3.0)))];
        let a = Automation::of(&specs, "pad", 2.0, 4).unwrap();
        assert_eq!(a.at(Setting::Pan, 0.0), Some(-1.0));
        assert_eq!(a.at(Setting::Pan, 2.0), Some(-1.0));
        assert!((a.at(Setting::Pan, 4.0).unwrap()).abs() < 1e-6);
        assert_eq!(a.at(Setting::Pan, 6.0), Some(1.0));
        assert_eq!(a.at(Setting::Pan, 7.9), Some(1.0));
        assert_eq!(a.at(Setting::Volume, 1.0), None);
        assert!(Automation::of(&specs, "bass", 2.0, 4).is_none());
    }

    #[test]
    fn ramps_on_one_setting_follow_each_other() {
        let specs = [spec(Setting::Reverb, 0.6, 0.1, Some((2.0, 3.0))), spec(Setting::Reverb, 0.0, 0.6, Some((0.0, 1.0)))];
        let a = Automation::of(&specs, "pad", 1.0, 4).unwrap();
        assert_eq!(a.at(Setting::Reverb, 0.0), Some(0.0));
        assert_eq!(a.at(Setting::Reverb, 1.5), Some(0.6));
        assert!((a.at(Setting::Reverb, 2.5).unwrap() - 0.35).abs() < 1e-6);
        assert_eq!(a.at(Setting::Reverb, 3.5), Some(0.1));
        assert_eq!(a.get(Setting::Reverb).unwrap().most(), 0.6);
    }

    #[test]
    fn frequencies_move_in_pitch_and_volume_in_loudness() {
        // Halfway from 400 to 6400 Hz is two octaves up: 1600.
        assert!((Setting::LowPass.between(400.0, 6400.0, 0.5) - 1600.0).abs() < 0.01);
        assert!((Setting::Volume.between(0.25, 1.0, 0.5) - 0.5).abs() < 1e-6);
        // A fade from silence comes in gently and arrives exactly.
        assert_eq!(Setting::Volume.between(0.0, 1.0, 0.0), 0.0);
        assert!((Setting::Volume.between(0.0, 1.0, 0.5) - 0.25).abs() < 1e-6);
        assert_eq!(Setting::Volume.between(1.0, 0.0, 1.0), 0.0);
        assert!((Setting::Pan.between(-1.0, 1.0, 0.25) + 0.5).abs() < 1e-6);
    }

    #[test]
    fn parameters_make_the_mix() {
        let control = |param: &str, target, setting, from, to| Control { param: param.into(), target, setting, from, to, line: 1 };
        let controls = [
            control("underwater", ControlTarget::Mix, Setting::LowPass, 20_000.0, 500.0),
            control("menu", ControlTarget::Mix, Setting::LowPass, 20_000.0, 2_000.0),
            control("underwater", ControlTarget::Mix, Setting::Volume, 1.0, 0.5),
            control("danger", ControlTarget::Layer(2), Setting::Volume, 0.0, 1.0),
        ];
        let params = [Param { name: "danger".into(), default: 0.25 }];
        let mut values = ParamValues::default();
        let start = values.mix(&controls, &params);
        assert_eq!(start.lowpass, Some(20_000.0));
        assert_eq!(start.volume, 1.0);
        assert!((start.layers[2] - 0.0625).abs() < 1e-6, "the default, eased in: {}", start.layers[2]);
        assert_eq!((start.layers[0], start.highpass), (1.0, None));
        // Under water: the deeper cut wins, the volume halves.
        values.set("underwater", 1.0, 0.0, &params);
        values.advance(1.0);
        let under = values.mix(&controls, &params);
        assert!((under.lowpass.unwrap() - 500.0).abs() < 0.01 && (under.volume - 0.5).abs() < 1e-6, "{:?}", under);
        // A glide takes its time from where the parameter was.
        values.set("danger", 1.0, 2.0, &params);
        values.advance(1.0);
        assert!((values.value("danger", &params) - 0.625).abs() < 1e-6);
        values.advance(5.0);
        assert_eq!(values.value("danger", &params), 1.0);
        // Through a song.json and back.
        for c in &controls {
            assert_eq!(Control::from_json(&c.to_json()), Some(Control { line: 0, ..c.clone() }));
        }
        assert_eq!(
            Control::from_json(&serde_json::json!({"param": "x", "target": "layer", "layer": 12, "setting": "volume", "from": 0, "to": 1})),
            None
        );
    }

    #[test]
    fn settings_round_trip_through_their_codes() {
        for s in Setting::ALL {
            assert_eq!(Setting::from_code(s.code()), s);
            assert_eq!(Setting::parse(s.name()), Some(s));
        }
    }
}
