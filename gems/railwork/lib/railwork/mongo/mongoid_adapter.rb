# frozen_string_literal: true

require "json"

# Lightweight Mongoid-compatible ODM backed by Railwork::Mongo::Client (OP_MSG
# + native Rust Railwork::BSON) for single-threaded WASI isolates.
module Mongoid
  class << self
    attr_reader :clients

    def configure
      yield self if block_given?
    end

    def load_configuration(hash)
      @clients = {}
      cfg = hash.is_a?(Hash) ? (hash["clients"] || hash[:clients] || hash) : {}
      default_cfg = cfg["default"] || cfg[:default] || cfg
      @clients[:default] = build_client(default_cfg)
    end

    def default_client
      @clients ||= {}
      @clients[:default] ||= Railwork::Mongo::Client.new(
        host: ENV["MONGO_HOST"] || "127.0.0.1",
        port: (ENV["MONGO_PORT"] || 27017).to_i,
        database: ENV["MONGO_DB"] || "railwork",
      )
    end

    def default_client=(client)
      @clients ||= {}
      @clients[:default] = client
    end

    private

    def build_client(cfg)
      if cfg["uri"] || cfg[:uri]
        Railwork::Mongo::Client.new(cfg["uri"] || cfg[:uri])
      else
        hosts = Array(cfg["hosts"] || cfg[:hosts])
        host, port = (hosts.first || "127.0.0.1:27017").to_s.split(":", 2)
        Railwork::Mongo::Client.new(
          host: cfg["host"] || cfg[:host] || host || "127.0.0.1",
          port: (cfg["port"] || cfg[:port] || port || 27017).to_i,
          database: cfg["database"] || cfg[:database] || "railwork",
          username: cfg["username"] || cfg[:username] || cfg.dig("options", "user"),
          password: cfg["password"] || cfg[:password] || cfg.dig("options", "password"),
          tls: !!(cfg["tls"] || cfg[:tls] || cfg.dig("options", "ssl")),
          data_api_url: cfg["data_api_url"] || cfg[:data_api_url],
          data_api_key: cfg["data_api_key"] || cfg[:data_api_key],
        )
      end
    end
  end

  module Document
    def self.included(base)
      base.extend(ClassMethods)
      base.field(:_id, type: Railwork::BSON::ObjectId)
    end

    module ClassMethods
      def fields_schema
        @fields_schema ||= {}
      end

      def field(name, type: String, default: nil)
        key = name.to_s
        fields_schema[key] = { type: type, default: default }
        define_method(key) { @attributes[key] }
        define_method("#{key}=") { |v| @attributes[key] = v }
      end

      def store_in(collection: nil, **_opts)
        @collection_name = collection.to_s if collection
      end

      def collection_name
        @collection_name ||= "#{name.split('::').last.downcase}s"
      end

      def mongo_client
        Mongoid.default_client
      end

      def create(attrs = {})
        doc = new(attrs)
        doc.save
        doc
      end

      def create!(attrs = {})
        doc = new(attrs)
        doc.save!
        doc
      end

      def find(id)
        oid = normalize_id(id)
        raw = mongo_client.find_one(collection_name, { "_id" => oid })
        return nil unless raw

        instantiate(raw)
      end

      def find_by(filter = {})
        raw = mongo_client.find_one(collection_name, normalize_filter(filter))
        raw ? instantiate(raw) : nil
      end

      def where(filter = {})
        mongo_client.find(collection_name, normalize_filter(filter)).map { |raw| instantiate(raw) }
      end

      def all
        where({})
      end

      def first
        raw = mongo_client.find_one(collection_name, {})
        raw ? instantiate(raw) : nil
      end

      def count(filter = {})
        mongo_client.count_documents(collection_name, normalize_filter(filter))
      end

      def delete_all(filter = {})
        mongo_client.delete_many(collection_name, normalize_filter(filter))["deleted_count"]
      end

      def instantiate(raw)
        obj = allocate
        obj.send(:hydrate!, raw)
        obj
      end

      private

      def normalize_id(id)
        return id if id.is_a?(Railwork::BSON::ObjectId)
        return Railwork::BSON::ObjectId.from_string(id.to_s) if id.to_s.match?(/\A[0-9a-fA-F]{24}\z/)

        id
      end

      def normalize_filter(filter)
        filter.each_with_object({}) do |(k, v), out|
          key = k.to_s
          key = "_id" if key == "id"
          out[key] = key == "_id" ? normalize_id(v) : v
        end
      end
    end

    attr_reader :attributes

    def initialize(attrs = {})
      @attributes = {}
      @persisted = false
      self.class.fields_schema.each do |k, meta|
        @attributes[k] = meta[:default].respond_to?(:call) ? meta[:default].call : meta[:default]
      end
      @attributes["_id"] ||= Railwork::BSON::ObjectId.new
      attrs.each do |k, v|
        key = k.to_s
        key = "_id" if key == "id"
        @attributes[key] = v
      end
    end

    def id
      @attributes["_id"]
    end

    def persisted?
      @persisted
    end

    def save
      @attributes["_id"] ||= Railwork::BSON::ObjectId.new
      client = self.class.mongo_client
      if @persisted
        updates = @attributes.reject { |k, _| k == "_id" }
        client.update_one(self.class.collection_name, { "_id" => @attributes["_id"] }, { "$set" => updates })
      else
        client.insert_one(self.class.collection_name, @attributes)
        @persisted = true
      end
      true
    end

    def save!
      save || raise(Railwork::Mongo::Error, "Failed to save #{self.class.name}")
    end

    def update(attrs = {})
      attrs.each { |k, v| @attributes[k.to_s] = v }
      save
    end

    def destroy
      return true unless @persisted

      self.class.mongo_client.delete_one(self.class.collection_name, { "_id" => @attributes["_id"] })
      @persisted = false
      true
    end

    def reload
      found = self.class.find(@attributes["_id"])
      raise Railwork::Mongo::Error, "Document not found" unless found

      @attributes = found.attributes.dup
      @persisted = true
      self
    end

    def as_json(_opts = nil)
      @attributes.each_with_object({}) do |(k, v), out|
        key = k == "_id" ? "id" : k
        out[key] = v.is_a?(Railwork::BSON::ObjectId) ? v.to_s : v
      end
    end

    def to_json(*_args)
      JSON.generate(as_json)
    end

    private

    def hydrate!(raw)
      @attributes = raw.transform_keys(&:to_s)
      @persisted = true
    end
  end
end unless defined?(Mongoid::Document)
