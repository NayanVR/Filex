//! A server in memory: the reference behaviour the real ones must match, and
//! what file operations are tested against.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use anyhow::Result;

use super::address::{Scheme, Server};
use super::fs::{CHUNK, Kind, RemoteEntry, RemoteError, RemoteFs, Sink, leaf};
use super::session::{Session, register};
use super::sftp::unwrap_canceled;

#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    File(Vec<u8>),
    Dir,
    Link(String),
}

#[derive(Default)]
pub struct Disk {
    pub nodes: BTreeMap<String, Node>,
    /// The next call fails as if the server had hung up.
    pub hang_up: bool,
    pub connections: usize,
}

#[derive(Clone, Default)]
pub struct FakeFs(pub Arc<Mutex<Disk>>);

impl FakeFs {
    /// Sign in to a fake server called `host`; returns its virtual root.
    pub fn serve(&self, host: &str) -> std::path::PathBuf {
        let server = Server {
            scheme: Scheme::Sftp,
            user: "test".into(),
            host: host.into(),
            port: 22,
        };
        let root = server.root();
        let disk = self.clone();
        let dial = move || {
            disk.0.lock().unwrap().connections += 1;
            Ok(Box::new(disk.clone()) as Box<dyn RemoteFs>)
        };
        let first = dial().unwrap();
        register(Session::new(server, first, Box::new(dial)));
        root
    }

    pub fn put(&self, path: &str, node: Node) {
        self.0.lock().unwrap().nodes.insert(path.into(), node);
    }

    pub fn get(&self, path: &str) -> Option<Node> {
        self.0.lock().unwrap().nodes.get(path).cloned()
    }

    fn disk(&self) -> Result<std::sync::MutexGuard<'_, Disk>> {
        let mut disk = self.0.lock().unwrap();
        if std::mem::take(&mut disk.hang_up) {
            return Err(RemoteError::Disconnected("idle".into()).into());
        }
        Ok(disk)
    }
}

impl Disk {
    fn node(&self, path: &str) -> Result<Node> {
        if path == "/" {
            return Ok(Node::Dir);
        }
        Ok(self.nodes.get(path).ok_or(RemoteError::NotFound)?.clone())
    }

    fn entry(&self, path: &str) -> Result<RemoteEntry> {
        let node = self.node(path)?;
        Ok(RemoteEntry {
            name: leaf(path).into(),
            size: match &node {
                Node::File(bytes) => bytes.len() as u64,
                _ => 0,
            },
            kind: match &node {
                Node::File(_) => Kind::File,
                Node::Dir => Kind::Dir,
                Node::Link(to) => Kind::Link {
                    to_dir: self.node(to).is_ok_and(|n| n == Node::Dir),
                },
            },
            modified: Some(UNIX_EPOCH),
        })
    }

    fn free(&self, path: &str) -> Result<()> {
        let parent = path.rsplit_once('/').map_or("/", |(parent, _)| parent);
        if self.node(if parent.is_empty() { "/" } else { parent })? != Node::Dir {
            return Err(RemoteError::NotFound.into());
        }
        if self.nodes.contains_key(path) {
            return Err(RemoteError::Exists.into());
        }
        Ok(())
    }

    fn below(&self, dir: &str) -> Vec<String> {
        let prefix = super::fs::join(dir, "");
        let inside = self.nodes.keys().filter(|path| path.starts_with(&prefix));
        inside.cloned().collect()
    }
}

impl RemoteFs for FakeFs {
    fn home(&mut self) -> Result<String> {
        Ok("/".into())
    }

    fn list(&mut self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let disk = self.disk()?;
        let dir = match disk.node(dir)? {
            Node::Link(to) => to,
            Node::Dir => dir.to_owned(),
            Node::File(_) => return Err(RemoteError::NotFound.into()),
        };
        let depth = super::fs::join(&dir, "").len();
        disk.below(&dir)
            .into_iter()
            .filter(|path| !path[depth..].contains('/'))
            .map(|path| disk.entry(&path))
            .collect()
    }

    fn stat(&mut self, path: &str) -> Result<RemoteEntry> {
        self.disk()?.entry(path)
    }

    fn read(&mut self, path: &str, sink: Sink) -> Result<()> {
        let disk = self.disk()?;
        let mut node = disk.node(path)?;
        if let Node::Link(to) = node {
            node = disk.node(&to)?;
        }
        drop(disk);
        match node {
            Node::File(bytes) => bytes.chunks(CHUNK).try_for_each(sink),
            _ => anyhow::bail!("not a file"),
        }
    }

    fn write(&mut self, path: &str, source: &mut dyn Read, replace: bool) -> Result<()> {
        if !replace || self.get(path).is_none() {
            self.disk()?.free(path)?;
        }
        // Like a real server, half a file stays when the client gives up.
        self.put(path, Node::File(Vec::new()));
        let mut buffer = vec![0; CHUNK];
        loop {
            let len = source.read(&mut buffer).map_err(unwrap_canceled)?;
            if len == 0 {
                return Ok(());
            }
            if let Some(Node::File(bytes)) = self.disk()?.nodes.get_mut(path) {
                bytes.extend_from_slice(&buffer[..len]);
            }
        }
    }

    fn make_dir(&mut self, path: &str) -> Result<()> {
        self.disk()?.free(path)?;
        self.put(path, Node::Dir);
        Ok(())
    }

    fn remove_file(&mut self, path: &str) -> Result<()> {
        let mut disk = self.disk()?;
        anyhow::ensure!(disk.node(path)? != Node::Dir, "is a folder");
        disk.nodes.remove(path);
        Ok(())
    }

    fn remove_dir(&mut self, path: &str) -> Result<()> {
        let mut disk = self.disk()?;
        anyhow::ensure!(disk.node(path)? == Node::Dir, "not a folder");
        anyhow::ensure!(disk.below(path).is_empty(), "not empty");
        disk.nodes.remove(path);
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let mut disk = self.disk()?;
        let node = disk.node(from)?;
        disk.free(to)?;
        for path in disk.below(from) {
            if let Some(node) = disk.nodes.remove(&path) {
                disk.nodes
                    .insert(format!("{to}{}", &path[from.len()..]), node);
            }
        }
        disk.nodes.remove(from);
        disk.nodes.insert(to.into(), node);
        Ok(())
    }
}
