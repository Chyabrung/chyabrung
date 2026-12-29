INSERT INTO posts (slug, title, body, created_at)
SELECT 'hello-chyabrung', 'Hello, Chyabrung 🥁', 'Your blog is up and running. Edit views/home.chy.rs to make it yours.', '2024-01-01T00:00:00Z'
WHERE NOT EXISTS (SELECT 1 FROM posts WHERE slug = 'hello-chyabrung');
