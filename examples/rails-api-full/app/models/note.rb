# frozen_string_literal: true

class Note
  include Mongoid::Document

  store_in collection: "notes"

  field :title, type: String
  field :body, type: String
  field :tags, type: Array, default: -> { [] }
  field :created_at, type: Time, default: -> { Time.now.utc }
end
