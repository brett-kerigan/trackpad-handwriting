use crate::geom::Point;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct TemplateEntry {
    label: char,
    // RON uses `[...]` list syntax for each point, which maps to Vec<f32> via serde seq.
    // Fixed-size [f32; 2] would require RON tuple syntax `(x, y)` instead.
    points: Vec<Vec<f32>>,
}

#[derive(Debug, Deserialize)]
struct TemplateSet {
    templates: Vec<TemplateEntry>,
}

/// Parse a RON template document into raw (label, polyline) pairs.
pub fn parse_ron(s: &str) -> Result<Vec<(String, Vec<Point>)>, ron::error::SpannedError> {
    let set: TemplateSet = ron::from_str(s)?;
    Ok(set
        .templates
        .into_iter()
        .map(|e| {
            let pts = e.points.into_iter().map(|v| Point { x: v[0], y: v[1] }).collect();
            (e.label.to_string(), pts)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_seed_format() {
        let s = r#"( templates: [ (label: 'l', points: [[0.5, 0.0], [0.5, 1.0]]) ] )"#;
        let parsed = parse_ron(s).expect("should parse");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "l");
        assert_eq!(parsed[0].1.len(), 2);
        assert_eq!(parsed[0].1[1], Point { x: 0.5, y: 1.0 });
    }

    #[test]
    fn loads_committed_template_file() {
        let s = include_str!("../../templates.ron");
        let parsed = parse_ron(s).expect("committed templates.ron must parse");
        assert!(parsed.iter().any(|(c, _)| c == "l"));
    }
}
