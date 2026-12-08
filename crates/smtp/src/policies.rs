use mail_auth::{ResolverCache, Txt};
use std::{borrow::Borrow, collections::HashMap, hash::Hash, sync::Mutex, time::Instant};
#[derive(Default)]
pub(super) struct Policies(pub(super) Mutex<HashMap<Box<str>, Txt>>);
impl ResolverCache<Box<str>, Txt> for Policies {
    fn get<Q>(&self, key: &Q) -> Option<Txt>
    where
        Box<str>: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn remove<Q>(&self, key: &Q) -> Option<Txt>
    where
        Box<str>: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.0.lock().unwrap().remove(key)
    }
    fn insert(&self, name: Box<str>, value: Txt, _: Instant) {
        self.0.lock().unwrap().insert(name, value);
    }
}
