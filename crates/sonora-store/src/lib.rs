pub mod artwork;
pub mod cache;
pub mod db;
pub mod keychain;

pub use artwork::{cover_hash, extract_palette_oklch, normalize_cover_url, ArtworkService};
pub use cache::{CacheManager, CoverSize};
pub use db::{
    generate_stable_item_id, Database, UpdatePrefsLoad, CURRENT_SCHEMA_VERSION, DEFAULT_LIBRARY_ID,
    DEFAULT_LIBRARY_TITLE, OFFICIAL_THEME_REGISTRY_URL, OFFICIAL_THEME_SOURCE_ID,
    OFFICIAL_THEME_SOURCE_NAME,
};
pub use keychain::{CredentialStore, MemoryCredentialStore, OsKeychainStore, StoredCredentials};
