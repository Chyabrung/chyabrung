use chyabrung::db::cache::CacheConfig;

pub fn cache() -> CacheConfig {
    CacheConfig::from_env()
}
