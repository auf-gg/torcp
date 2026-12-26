//! pbTrafficPaint/tmTrafficTimer and Functions.SampleDown (largest triangle three buckets).

use egui::{Align2, Color32, FontId, Pos2, Sense, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};
use tcp_core::model::SpeedSample;

use crate::i18n_shim::tr;

pub const PLOT_INTERVALS: [usize; 9] = [60, 300, 900, 1800, 3600, 10800, 21600, 43200, 86400];

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct TrafficGraph {
    pub period: usize,
    pub download: bool,
    pub upload: bool,
}

impl Default for TrafficGraph {
    fn default() -> Self {
        Self {
            period: 1,
            download: true,
            upload: true,
        }
    }
}

/// `BytesFormat(speed) + '/' + TransStr('180')`.
pub fn speed(value: u64) -> String {
    format!("{}/{}", bytes(value), tr("180", "s"))
}

/// `BytesFormat` with the current language's size prefixes (`DEFAULT_PREFIXES`) and the OS
/// locale's decimal separator.
pub fn bytes(value: u64) -> String {
    let lang = tcp_core::i18n::current();
    let labels: Vec<&str> = lang.prefixes().iter().map(String::as_str).collect();
    let text = if labels.is_empty() {
        tcp_core::format::bytes_format(value as f64, &["B", "KB", "MB", "GB", "TB", "PB", "EB"])
    } else {
        tcp_core::format::bytes_format(value as f64, &labels)
    };
    match crate::i18n_shim::decimal_separator() {
        '.' => text,
        separator => text.replacen('.', &separator.to_string(), 1),
    }
}

/// LTTB preserves first/last and large spikes. Tiny thresholds keep the original as in Delphi.
pub fn sample_down(data: &[[f64; 2]], threshold: usize) -> Vec<[f64; 2]> {
    if threshold >= data.len() || threshold < 3 {
        return data.to_vec();
    }
    let every = (data.len() - 2) as f64 / (threshold - 2) as f64;
    let mut out = Vec::with_capacity(threshold);
    out.push(data[0]);
    let mut a = 0;
    for i in 0..threshold - 2 {
        let start = (((i + 1) as f64 * every).floor() as usize + 1).min(data.len() - 1);
        let end = (((i + 2) as f64 * every).floor() as usize + 1)
            .min(data.len())
            .max(start + 1);
        let average = data[start..end]
            .iter()
            .fold([0.0, 0.0], |acc, p| [acc[0] + p[0], acc[1] + p[1]]);
        let avg = [
            average[0] / (end - start) as f64,
            average[1] / (end - start) as f64,
        ];
        let range_start = (i as f64 * every).floor() as usize + 1;
        let range_end = (((i + 1) as f64 * every).floor() as usize + 1).min(data.len() - 1);
        let mut best = range_start;
        let mut max_area = -1.0;
        for index in range_start..range_end {
            let area = ((data[a][0] - avg[0]) * (data[index][1] - data[a][1])
                - (data[a][0] - data[index][0]) * (avg[1] - data[a][1]))
                .abs();
            if area > max_area {
                max_area = area;
                best = index;
            }
        }
        out.push(data[best]);
        a = best;
    }
    out.push(data[data.len() - 1]);
    out
}

impl TrafficGraph {
    /// `miTrafficPeriod` and `miSelectGraph`.
    pub fn menu(&mut self, ui: &mut Ui) {
        ui.menu_button(tr("589", "Period"), |ui| {
            for i in 0..PLOT_INTERVALS.len() {
                ui.radio_value(&mut self.period, i, period_label(i));
            }
        });
        ui.menu_button(tr("590", "Show Graphs"), |ui| {
            ui.checkbox(&mut self.download, tr("212", "Download"));
            ui.checkbox(&mut self.upload, tr("213", "Upload"));
        });
    }

    /// Fills the space of `ui`; the period and the lines are chosen in the context menu.
    pub fn show(&mut self, ui: &mut Ui, samples: &[SpeedSample]) {
        self.period = self.period.min(PLOT_INTERVALS.len() - 1);
        let period = PLOT_INTERVALS[self.period];
        let samples = &samples[samples.len().saturating_sub(period)..];
        let down_max = samples.iter().map(|s| s.down).max().unwrap_or(0);
        let up_max = samples.iter().map(|s| s.up).max().unwrap_or(0);
        let max = (if self.download { down_max } else { 0 })
            .max(if self.upload { up_max } else { 0 })
            .max(1) as f32;
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size().max(vec2(100.0, 60.0)), Sense::click());
        response.context_menu(|ui| self.menu(ui));
        let plot =
            egui::Rect::from_min_max(rect.min + vec2(60.0, 10.0), rect.max - vec2(8.0, 20.0));
        let painter = ui.painter_at(rect);
        let grid = Stroke::new(0.6, ui.visuals().weak_text_color().gamma_multiply(0.5));
        for i in 0..=6 {
            let x = egui::lerp(plot.x_range(), i as f32 / 6.0);
            painter.line_segment(
                [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                grid,
            );
        }
        for i in 0..=4 {
            let y = egui::lerp(plot.y_range(), i as f32 / 4.0);
            painter.line_segment(
                [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                grid,
            );
            painter.text(
                Pos2::new(plot.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                bytes((max * (1.0 - i as f32 / 4.0)) as u64),
                FontId::proportional(11.0),
                ui.visuals().text_color(),
            );
        }
        painter.text(
            plot.left_bottom() + vec2(0.0, 5.0),
            Align2::LEFT_TOP,
            format!("-{}", period_label(self.period)),
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
        painter.text(
            plot.right_bottom() + vec2(0.0, 5.0),
            Align2::RIGHT_TOP,
            format!("0 {}", tr("180", "s")),
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
        for (down, visible, color) in [
            (true, self.download, Color32::from_rgb(100, 190, 70)),
            (false, self.upload, Color32::from_rgb(55, 155, 245)),
        ] {
            if !visible || samples.len() < 2 {
                continue;
            }
            let points: Vec<_> = samples
                .iter()
                .enumerate()
                .map(|(i, s)| [i as f64, if down { s.down } else { s.up } as f64])
                .collect();
            let points = sample_down(&points, plot.width().max(3.0) as usize);
            let offset = period.saturating_sub(samples.len());
            let points: Vec<_> = points
                .iter()
                .map(|p| {
                    Pos2::new(
                        plot.left()
                            + (p[0] as f32 + offset as f32) / (period - 1) as f32 * plot.width(),
                        plot.bottom() - p[1] as f32 / max * plot.height(),
                    )
                })
                .collect();
            painter.add(egui::Shape::line(points, Stroke::new(1.2, color)));
        }
        if let Some(pos) = response.hover_pos() {
            let index = (((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0)
                * period.saturating_sub(1) as f32) as usize;
            if let Some(sample) = index
                .checked_sub(period.saturating_sub(samples.len()))
                .and_then(|i| samples.get(i))
            {
                response.on_hover_text(format!(
                    "↓ {}  ↑ {}",
                    speed(sample.down.into()),
                    speed(sample.up.into())
                ));
            }
        }
    }
}

/// `miPeriod*` captions: "5 minutes", "1 hour" in the current language.
pub(crate) fn period_label(index: usize) -> String {
    use tcp_core::i18n::TimeUnit;
    let seconds = PLOT_INTERVALS[index] as i64;
    let lang = tcp_core::i18n::current();
    if seconds < 3600 {
        lang.translate_time(seconds / 60, TimeUnit::Minute, false)
    } else {
        lang.translate_time(seconds / 3600, TimeUnit::Hour, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn downsampling_preserves_bounds_and_peak() {
        let data: Vec<_> = (0..1000)
            .map(|i| [i as f64, if i == 502 { 1000.0 } else { 0.0 }])
            .collect();
        let result = sample_down(&data, 60);
        assert_eq!(result.len(), 60);
        assert_eq!(result.first(), data.first());
        assert_eq!(result.last(), data.last());
        assert!(result.contains(&[502.0, 1000.0]));
        assert!(result.windows(2).all(|pair| pair[0][0] < pair[1][0]));
    }
    #[test]
    fn empty_tiny_and_every_threshold() {
        assert!(sample_down(&[], 10).is_empty());
        let data: Vec<_> = (0..100).map(|i| [i as f64, i as f64]).collect();
        for threshold in 0..=102 {
            let sampled = sample_down(&data, threshold);
            assert_eq!(
                sampled.len(),
                if (3..100).contains(&threshold) {
                    threshold
                } else {
                    100
                }
            );
        }
    }
}
