# frozen_string_literal: true

# Railwork::Railtie — configures Rails 8 for single-threaded stateless WASI
# isolates:
#  - Routes Rails.logger to $stdout (no file-based logging)
#  - Disables file reloader, eager loads app code, disables Rack::Sendfile
#  - Wires ActiveSupport::Cache::RailworkStore (Railwork::KV)
#  - Wires ActiveJob::QueueAdapters::RailworkAdapter (Railwork::Queue)
#  - Mounts Railwork::QueueMiddleware at /_railwork/queue
#  - Registers railwork_postgresql (and aliases postgresql inside Wasm)

module Railwork
  def self.configure_rails!(app)
    cfg = app.config
    cfg.enable_reloading = false if cfg.respond_to?(:enable_reloading=)
    cfg.cache_classes = true if cfg.respond_to?(:cache_classes=)
    cfg.eager_load = true if cfg.respond_to?(:eager_load=)
    cfg.consider_all_requests_local = false if cfg.respond_to?(:consider_all_requests_local=)
    cfg.log_level = :info if cfg.respond_to?(:log_level=)

    if defined?(ActiveSupport::Logger)
      stdout_logger = ActiveSupport::Logger.new($stdout)
      cfg.logger = defined?(ActiveSupport::TaggedLogging) ? ActiveSupport::TaggedLogging.new(stdout_logger) : stdout_logger
    else
      cfg.logger = Logger.new($stdout) if defined?(Logger)
    end

    cfg.cache_store = :railwork_store if cfg.respond_to?(:cache_store=)
    if cfg.respond_to?(:active_job) && cfg.active_job.respond_to?(:queue_adapter=)
      cfg.active_job.queue_adapter = :railwork
    end
    if cfg.respond_to?(:action_dispatch) && cfg.action_dispatch.respond_to?(:x_sendfile_header=)
      cfg.action_dispatch.x_sendfile_header = nil
    end
    if cfg.respond_to?(:middleware)
      cfg.middleware.delete(Rack::Sendfile) if defined?(Rack::Sendfile)
      if defined?(Railwork::QueueMiddleware)
        cfg.middleware.use(Railwork::QueueMiddleware)
      end
    end
  end
end

if defined?(Rails::Railtie)
  module Railwork
    class Railtie < Rails::Railtie
      config.before_configuration do |app|
        Railwork.configure_rails!(app)
      end

      initializer "railwork.active_record", before: "active_record.initialize_database" do
        if defined?(ActiveRecord::ConnectionAdapters)
          ActiveRecord::ConnectionAdapters.register(
            "railwork_postgresql",
            "ActiveRecord::ConnectionAdapters::RailworkPostgresqlAdapter",
            "active_record/connection_adapters/railwork_postgresql_adapter"
          )
          if defined?(Railwork::VFS)
            ActiveRecord::ConnectionAdapters.register(
              "postgresql",
              "ActiveRecord::ConnectionAdapters::RailworkPostgresqlAdapter",
              "active_record/connection_adapters/railwork_postgresql_adapter"
            )
          end
          if Railwork.wasm?
            %w[railwork_d1 d1].each do |name|
              ActiveRecord::ConnectionAdapters.register(
                name,
                "ActiveRecord::ConnectionAdapters::RailworkD1Adapter",
                "active_record/connection_adapters/railwork_d1_adapter"
              )
            end
          end
        end
      end

      initializer "railwork.cache" do
        Rails.cache = ActiveSupport::Cache::RailworkStore.new if defined?(ActiveSupport::Cache::RailworkStore)
      end
    end
  end
end
