//! The trees by folder. Whatever takes one to change it drops the rows it had worked out.

use std::collections::HashMap;

use super::Tree;

#[derive(Default)]
pub struct Trees(HashMap<String, Tree>);

impl Trees {
    pub fn get(&self, cwd: &str) -> Option<&Tree> {
        self.0.get(cwd)
    }

    pub fn get_mut(&mut self, cwd: &str) -> Option<&mut Tree> {
        self.0.get_mut(cwd).map(changing)
    }

    /// The tree of `cwd`, made if it is new.
    pub fn entry(&mut self, cwd: String) -> &mut Tree {
        changing(self.0.entry(cwd).or_default())
    }
}

fn changing(tree: &mut Tree) -> &mut Tree {
    tree.rows.take();
    tree
}
