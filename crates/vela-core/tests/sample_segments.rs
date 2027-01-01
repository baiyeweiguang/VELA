//! A topology change is a local cut, not a reason to hold a whole track.
use vela_core::{Execution, Options, Output};

#[test]
fn continuous_runs_survive_a_change_in_path_or_point_count() {
    for (tag, key, prefix, tail) in [
        ("path", "d", "M", "L20 20"),
        ("polyline", "points", "", " 20 20"),
    ] {
        let source = format!(
            r#"vela! 0.9;duration! 2s;
svg! {{ {tag}! {key}=$("{prefix}"+(time*time)+" 0 10 10"+(time<1?"":"{tail}")); }}"#
        );
        let mut vm = Execution::new(Options::default());
        vm.compile(Output::SVG, &source).unwrap();
        let attrs = &vm.document.nodes[0].children[0].children[0].attrs;
        assert_eq!(attrs["attributeName"], key);
        assert_ne!(attrs.get("calcMode").map(String::as_str), Some("discrete"));
        let times = attrs["keyTimes"].split(';').collect::<Vec<_>>();
        let values = attrs["values"].split(';').collect::<Vec<_>>();
        assert_eq!(times.len(), values.len());
        let cuts = times
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[0] == w[1])
            .collect::<Vec<_>>();
        assert_eq!(cuts.len(), 1);
        let i = cuts[0].0;
        assert_eq!(times[i].parse::<f64>().unwrap(), 0.5);
        assert!(!values[i].ends_with(tail));
        assert!(values[i + 1].ends_with(tail));
        assert_ne!(values[0], values[i]);
        assert_ne!(values[i + 1], *values.last().unwrap());
    }
}
