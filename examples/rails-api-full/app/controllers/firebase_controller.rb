# frozen_string_literal: true

require "json"

module RailsApiFull
  class FirebaseController
    def self.index(env)
      docs = RailsApiFull.firestore(env).list_documents("items")
      [200, { "content-type" => "application/json" }, [JSON.generate({ "user" => env["firebase.user"], "documents" => docs })]]
    end

    def self.create(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      doc = RailsApiFull.firestore(env).create_document("items", payload, document_id: payload["id"])
      if payload["rtdb_sync"]
        RailsApiFull.rtdb(env).set("items/#{doc['id']}", payload)
      end
      [201, { "content-type" => "application/json" }, [JSON.generate(doc)]]
    end

    def self.show(env, id)
      doc = RailsApiFull.firestore(env).get_document("items/#{id}")
      [200, { "content-type" => "application/json" }, [JSON.generate(doc)]]
    rescue Railwork::Firebase::FirestoreError => e
      [e.status, { "content-type" => "application/json" }, [JSON.generate({ "error" => e.message })]]
    end
  end
end
