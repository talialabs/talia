//! What the feature says of itself.

use talia_app::{EnvironmentCapabilities, Registry};
use talia_files::FilesFeature;

#[test]
fn the_feature_announces_the_ignored_files_it_can_list_and_search() {
    let mut app = Registry::new();
    app.add(&FilesFeature);
    let announced = &app.slot::<EnvironmentCapabilities>().0;
    for name in ["ignoredFileListing", "ignoredFileSearch"] {
        assert_eq!(announced.get(name), Some(&true.into()), "{name}");
    }
}
