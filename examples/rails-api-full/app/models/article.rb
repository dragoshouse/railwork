# frozen_string_literal: true

require "json"

module RailsApiFull
  class Article
    attr_accessor :id, :title, :body, :published, :created_at

    def self.client=(c)
      @client = c
      @migrated = false
    end

    def self.client
      @client or raise("Article.client not configured")
    end

    def self.ensure_migrated!
      return if @migrated

      Migration001CreateArticles.up(client)
      @migrated = true
    end

    def self.all
      ensure_migrated!
      res = client.exec("SELECT id, title, body, published, created_at FROM articles ORDER BY id ASC")
      res.rows.map { |r| from_row(res.columns, r) }
    end

    def self.find(id)
      ensure_migrated!
      res = client.exec(
        "SELECT id, title, body, published, created_at FROM articles WHERE id = $1 LIMIT 1",
        [id.to_i]
      )
      return nil if res.rows.empty?

      from_row(res.columns, res.rows.first)
    end

    def self.create!(attrs)
      ensure_migrated!
      title = attrs.fetch("title").to_s
      body = attrs.fetch("body").to_s
      published = attrs.key?("published") ? !!attrs["published"] : true
      res = client.exec(
        "INSERT INTO articles (title, body, published) VALUES ($1, $2, $3) RETURNING id, title, body, published, created_at",
        [title, body, published]
      )
      from_row(res.columns, res.rows.first)
    end

    def self.update!(id, attrs)
      ensure_migrated!
      title = attrs["title"]
      body = attrs["body"]
      res = client.exec(
        "UPDATE articles SET title = COALESCE($1, title), body = COALESCE($2, body) WHERE id = $3 RETURNING id, title, body, published, created_at",
        [title, body, id.to_i]
      )
      return nil if res.rows.empty?

      from_row(res.columns, res.rows.first)
    end

    def self.delete!(id)
      ensure_migrated!
      res = client.exec("DELETE FROM articles WHERE id = $1 RETURNING id", [id.to_i])
      !res.rows.empty?
    end

    def self.from_row(cols, vals)
      h = cols.zip(vals).to_h
      new(
        id: h["id"].to_i,
        title: h["title"],
        body: h["body"],
        published: h["published"],
        created_at: h["created_at"]
      )
    end

    def initialize(id:, title:, body:, published:, created_at:)
      @id = id
      @title = title
      @body = body
      @published = published
      @created_at = created_at
    end

    def as_json(_opts = nil)
      {
        "id" => @id,
        "title" => @title,
        "body" => @body,
        "published" => @published,
        "created_at" => @created_at,
      }
    end
  end
end
