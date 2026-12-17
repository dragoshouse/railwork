# frozen_string_literal: true

# Railwork: statically linked CRuby on wasm32-wasip1 for V8 isolates.

module Railwork
  VERSION = "0.3.0.alpha.1" unless const_defined?(:VERSION, false)

  def self.wasm?
    RUBY_PLATFORM.include?("wasm")
  end

  %w[
    railwork/stdlib_shims
    railwork/net_http_patch
    railwork/rack_bridge
    active_support/cache/railwork_store
    active_job/queue_adapters/railwork_adapter
    railwork/railtie
  ].each do |feat|
    require feat
  end

  def self.boot(config_ru_path = "/app/config.ru")
    RackBridge.load_config_ru(config_ru_path)
  end

  def self.run(app)
    RackBridge.app = app
  end
end
