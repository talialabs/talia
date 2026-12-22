//! Which Pi runs (`parseGenericCliVersion`), and the versions that are not run
//! whatever the manifest says (the `pi` entry of upstream's policy).

const RECOMMENDED: &str = ">=1.0.0";

/// The first `x.y.z` of what `pi --version` prints.
pub fn parse(output: &str) -> Option<String> {
    regex!(VERSION, r"(?-u:\b)v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)");
    VERSION.captures(output).map(|found| found[1].to_owned())
}

fn broken(version: &str) -> bool {
    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next()) < (0, 84, 3)
}

/// Why a version is not run at all.
pub fn refusal(version: &str) -> Option<String> {
    broken(version).then(|| {
        format!(
            "Pi {version} does not work with this T3 Code release. Update Pi to {RECOMMENDED}, then retry."
        )
    })
}
