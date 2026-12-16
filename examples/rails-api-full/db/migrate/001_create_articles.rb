# frozen_string_literal: true

module RailsApiFull
  class Migration001CreateArticles
    def self.up(pg_client)
      pg_client.exec(<<~SQL)
        CREATE TABLE IF NOT EXISTS schema_migrations (
          version VARCHAR(255) PRIMARY KEY
        )
      SQL
      pg_client.exec(<<~SQL)
        CREATE TABLE IF NOT EXISTS articles (
          id BIGSERIAL PRIMARY KEY,
          title VARCHAR(255) NOT NULL,
          body TEXT NOT NULL,
          published BOOLEAN NOT NULL DEFAULT true,
          created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
      SQL
      pg_client.exec(
        "INSERT INTO schema_migrations (version) VALUES ($1) ON CONFLICT DO NOTHING",
        ["001"]
      )
    end
  end
end
