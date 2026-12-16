# frozen_string_literal: true

require "json"

module RailsApiFull
  class NotesController
    def self.index(_env)
      notes = Note.all.map(&:as_json)
      [200, { "content-type" => "application/json" }, [JSON.generate({ "notes" => notes })]]
    end

    def self.show(_env, id)
      note = Note.find(id)
      return [404, { "content-type" => "application/json" }, ['{"error":"not_found"}']] unless note

      [200, { "content-type" => "application/json" }, [JSON.generate(note.as_json)]]
    end

    def self.create(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      note = Note.create!(
        title: payload.fetch("title").to_s,
        body: payload.fetch("body").to_s,
        tags: Array(payload["tags"])
      )
      [201, { "content-type" => "application/json" }, [JSON.generate(note.as_json)]]
    end

    def self.destroy(_env, id)
      note = Note.find(id)
      return [404, { "content-type" => "application/json" }, ['{"error":"not_found"}']] unless note

      note.destroy
      [200, { "content-type" => "application/json" }, [JSON.generate({ "deleted" => id.to_s })]]
    end
  end
end
