CREATE TABLE posts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    title VARCHAR(255) NOT NULL,
    body TEXT NOT NULL,
    published BOOLEAN NOT NULL DEFAULT 0,
    created_at VARCHAR(40) NULL,
    updated_at VARCHAR(40) NULL
);

CREATE INDEX posts_user_id_index ON posts (user_id);
