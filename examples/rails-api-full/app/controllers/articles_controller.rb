# frozen_string_literal: true

require "json"

module RailsApiFull
  class ArticlesController
    def self.index(_env)
      items = Article.all.map(&:as_json)
      [200, { "content-type" => "application/json" }, [JSON.generate({ "articles" => items })]]
    end

    def self.show(_env, id)
      item = Article.find(id)
      return [404, { "content-type" => "application/json" }, ['{"error":"not_found"}']] unless item

      [200, { "content-type" => "application/json" }, [JSON.generate(item.as_json)]]
    end

    def self.create(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      item = Article.create!(payload)
      [201, { "content-type" => "application/json" }, [JSON.generate(item.as_json)]]
    end

    def self.update(env, id)
      payload = JSON.parse(RailsApiFull.read_body(env))
      item = Article.update!(id, payload)
      return [404, { "content-type" => "application/json" }, ['{"error":"not_found"}']] unless item

      [200, { "content-type" => "application/json" }, [JSON.generate(item.as_json)]]
    end

    def self.destroy(_env, id)
      deleted = Article.delete!(id)
      return [404, { "content-type" => "application/json" }, ['{"error":"not_found"}']] unless deleted

      [200, { "content-type" => "application/json" }, [JSON.generate({ "deleted" => id.to_i })]]
    end
  end
end
