//! Seeders, model factories and a tiny fake-data generator.
//!
//! ```ignore
//! impl Factory for User {
//!     fn definition(f: &mut Faker) -> Self {
//!         User { id: 0, name: f.name(), email: f.email() }
//!     }
//! }
//!
//! let users = User::factory().count(10).state(|u| u.admin = true).create(&db).await?;
//! ```

use crate::db::Db;
use crate::model::Model;
use chyabrung_core::Result;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// A database seeder.
#[async_trait::async_trait]
pub trait Seeder: Send + Sync {
    /// Seeder name (for logs).
    fn name(&self) -> &str {
        std::any::type_name::<Self>()
    }
    /// Insert data.
    async fn run(&self, db: &Db) -> Result<()>;
}

/// Run several seeders in order.
pub async fn run_seeders(db: &Db, seeders: &[&dyn Seeder]) -> Result<()> {
    for s in seeders {
        tracing::info!("seeding: {}", s.name());
        s.run(db).await?;
    }
    Ok(())
}

const FIRST: &[&str] = &[
    "Aarav", "Maya", "Sujan", "Anita", "Bikash", "Priya", "Liam", "Olivia", "Noah", "Emma", "Kiran", "Sita", "Ravi",
    "Asha", "Leo", "Zara", "Tenzing", "Pema", "Arjun", "Nina",
];
const LAST: &[&str] = &[
    "Limbu", "Rai", "Gurung", "Sherpa", "Thapa", "Shrestha", "Smith", "Johnson", "Garcia", "Kim", "Tamang", "Magar",
    "Brown", "Lee", "Martin", "Silva",
];
const WORDS: &[&str] = &[
    "rhythm", "drum", "river", "mountain", "cloud", "swift", "quiet", "bright", "forest", "stone", "echo", "lantern",
    "harvest", "valley", "spark", "ember", "meadow", "summit", "breeze", "anchor", "orbit", "pixel", "signal", "canvas",
];

/// A small fake-data generator (deterministic with [`Faker::seeded`]).
#[derive(Debug)]
pub struct Faker {
    rng: StdRng,
    counter: u64,
}

impl Default for Faker {
    fn default() -> Self {
        Self { rng: StdRng::from_entropy(), counter: 0 }
    }
}

impl Faker {
    /// A random faker.
    pub fn new() -> Self {
        Self::default()
    }
    /// A deterministic faker.
    pub fn seeded(seed: u64) -> Self {
        Self { rng: StdRng::seed_from_u64(seed), counter: 0 }
    }
    fn pick(&mut self, list: &[&str]) -> String {
        list[self.rng.gen_range(0..list.len())].to_string()
    }
    /// A first name.
    pub fn first_name(&mut self) -> String {
        self.pick(FIRST)
    }
    /// A last name.
    pub fn last_name(&mut self) -> String {
        self.pick(LAST)
    }
    /// A full name.
    pub fn name(&mut self) -> String {
        format!("{} {}", self.first_name(), self.last_name())
    }
    /// A unique email address.
    pub fn email(&mut self) -> String {
        self.counter += 1;
        let n: u32 = self.rng.gen_range(100..999);
        format!("{}.{}{}{}@example.com", self.first_name().to_lowercase(), self.last_name().to_lowercase(), n, self.counter)
    }
    /// A random word.
    pub fn word(&mut self) -> String {
        self.pick(WORDS)
    }
    /// A sentence of `n` words.
    pub fn sentence(&mut self, n: usize) -> String {
        let words: Vec<String> = (0..n.max(1)).map(|_| self.word()).collect();
        let mut s = words.join(" ");
        if let Some(f) = s.get(0..1) {
            s = f.to_uppercase() + &s[1..];
        }
        s + "."
    }
    /// A paragraph of `n` sentences.
    pub fn paragraph(&mut self, n: usize) -> String {
        (0..n.max(1)).map(|_| { let k = self.rng.gen_range(5..12); self.sentence(k) }).collect::<Vec<_>>().join(" ")
    }
    /// An integer in `[min, max]`.
    pub fn number(&mut self, min: i64, max: i64) -> i64 {
        if min >= max {
            return min;
        }
        self.rng.gen_range(min..=max)
    }
    /// A boolean.
    pub fn boolean(&mut self) -> bool {
        self.rng.gen_bool(0.5)
    }
    /// A URL-friendly slug.
    pub fn slug(&mut self) -> String {
        self.counter += 1;
        format!("{}-{}-{}", self.word(), self.word(), self.counter)
    }
}

/// A model that can generate fake instances.
pub trait Factory: Model {
    /// Build one fake instance. Set the primary key to `0` to let the database assign it.
    fn definition(f: &mut Faker) -> Self;

    /// Start a factory builder.
    fn factory() -> FactoryBuilder<Self> {
        FactoryBuilder { count: 1, states: Vec::new(), faker: Faker::new() }
    }
}

type StateFn<M> = Box<dyn Fn(&mut M) + Send + Sync>;

/// Builder returned by [`Factory::factory`].
pub struct FactoryBuilder<M> {
    count: usize,
    states: Vec<StateFn<M>>,
    faker: Faker,
}

impl<M: Factory> FactoryBuilder<M> {
    /// How many to build.
    pub fn count(mut self, n: usize) -> Self {
        self.count = n;
        self
    }
    /// Apply a modification to each instance.
    pub fn state(mut self, f: impl Fn(&mut M) + Send + Sync + 'static) -> Self {
        self.states.push(Box::new(f));
        self
    }
    /// Use a deterministic seed.
    pub fn seed(mut self, seed: u64) -> Self {
        self.faker = Faker::seeded(seed);
        self
    }
    /// Build instances without saving.
    pub fn make(mut self) -> Vec<M> {
        (0..self.count)
            .map(|_| {
                let mut m = M::definition(&mut self.faker);
                for s in &self.states {
                    s(&mut m);
                }
                m
            })
            .collect()
    }
    /// Build and insert, returning the stored models. Every value is saved as
    /// set, `guarded` columns included.
    pub async fn create(self, db: &Db) -> Result<Vec<M>> {
        let items = self.make();
        let mut out = Vec::with_capacity(items.len());
        for m in items {
            out.push(M::on(db).force_create(&m.stored()?).await?);
        }
        Ok(out)
    }
}
