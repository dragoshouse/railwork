# frozen_string_literal: true

# This fixture has no secret-dependent Rack construction. Network clients and
# runtime binding reads live in request handlers; other apps can defer config.ru.
env_rb = if File.exist?("/app/config/environment.rb") || (defined?(Railwork::VFS) && Railwork::VFS.exist?("/app/config/environment.rb"))
           "/app/config/environment.rb"
         else
           File.expand_path("environment.rb", __dir__)
         end

src = Railwork::RackBridge.read_app_file(env_rb)
raise "Missing #{env_rb}" unless src

eval(src, TOPLEVEL_BINDING, env_rb, 1)


Railwork.run(RailsApiFull.rack_app)
