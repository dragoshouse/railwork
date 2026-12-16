# frozen_string_literal: true

env_rb = if File.exist?("/app/config/environment.rb") || (defined?(Railwork::VFS) && Railwork::VFS.exist?("/app/config/environment.rb"))
           "/app/config/environment.rb"
         else
           File.expand_path("config/environment.rb", __dir__)
         end

src = Railwork::RackBridge.read_app_file(env_rb)
raise "Missing #{env_rb}" unless src

eval(src, TOPLEVEL_BINDING, env_rb, 1)

run RailsApiFull.rack_app
