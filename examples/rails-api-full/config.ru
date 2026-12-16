# frozen_string_literal: true

unless defined?(RailsApiFull::Router)
  preload = File.exist?("/app/config/railwork.preload.rb") ? "/app/config/railwork.preload.rb" :
    File.expand_path("config/railwork.preload.rb", __dir__)
  source = Railwork::RackBridge.read_app_file(preload)
  raise "Missing Railwork preload" unless source

  eval(source, TOPLEVEL_BINDING, preload, 1)
end

run Railwork::RackBridge.app || RailsApiFull.rack_app
