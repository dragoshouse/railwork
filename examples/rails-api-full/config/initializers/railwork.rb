# frozen_string_literal: true

require "yaml"
require "json"

module RailsApiFull
  class << self
    def root_path
      File.exist?("/app/config.ru") || (defined?(Railwork::VFS) && Railwork::VFS.exist?("/app/config.ru")) ? "/app" : File.expand_path("..", __dir__)
    end

    def read_config_file(rel)
      path = "#{root_path}/#{rel}"
      Railwork::RackBridge.read_app_file(path)
    end

    def read_body(env)
      inp = env["rack.input"]
      return "" unless inp

      if inp.respond_to?(:rewind)
        inp.rewind
      end
      inp.respond_to?(:read) ? inp.read.to_s : inp.to_s
    end

    def configure_clients!(env = {})
      pg_port = env["HTTP_X_RW_PG_PORT"] || ENV["PG_PORT"]
      mongo_port = env["HTTP_X_RW_MONGO_PORT"] || ENV["MONGO_PORT"]
      fb_url = env["HTTP_X_RW_FIREBASE_URL"] || ENV["FIRESTORE_BASE_URL"]

      db_cfg = Psych.safe_load(read_config_file("config/database.yml") || "")["production"] || {}
      db_cfg["port"] = pg_port.to_i if pg_port && !pg_port.empty?
      db_cfg["host"] = env["HTTP_X_RW_PG_HOST"] if env["HTTP_X_RW_PG_HOST"]
      if @pg_port_active != db_cfg["port"]
        @pg_client = Railwork::Postgres::WireClient.new(db_cfg)
        @pg_port_active = db_cfg["port"]
        Article.client = @pg_client
      end

      m_cfg = Psych.safe_load(read_config_file("config/mongoid.yml") || "") || {}
      if mongo_port && !mongo_port.empty?
        m_cfg = { "clients" => { "default" => { "database" => "railwork_mongo", "hosts" => ["127.0.0.1:#{mongo_port.to_i}"] } } }
      end
      if @mongo_port_active != mongo_port
        Mongoid.load_configuration(m_cfg)
        @mongo_port_active = mongo_port
      end

      @firebase_base_url = fb_url if fb_url && !fb_url.empty?
      @firebase_project = env["HTTP_X_RW_FIREBASE_PROJECT"] || ENV["FIREBASE_PROJECT_ID"] || "railwork-demo"
    end

    def cache
      @cache ||= ActiveSupport::Cache::RailworkStore.new(namespace: "rails_api_full")
    end

    def firebase_auth(env = {})
      configure_clients!(env)
      base = @firebase_base_url || "http://127.0.0.1:18080"
      Railwork::Firebase::Auth.new(
        project_id: @firebase_project || "railwork-demo",
        certs_url: "#{base}/jwks"
      )
    end

    def firestore(env = {})
      configure_clients!(env)
      base = @firebase_base_url || "http://127.0.0.1:18080"
      Railwork::Firebase::Firestore.new(
        project_id: @firebase_project || "railwork-demo",
        base_url: "#{base}/v1"
      )
    end

    def rtdb(env = {})
      configure_clients!(env)
      base = @firebase_base_url || "http://127.0.0.1:18080"
      Railwork::Firebase::RTDB.new(database_url: "#{base}/rtdb")
    end
  end
end
