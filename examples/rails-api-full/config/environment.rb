# frozen_string_literal: true

app_rb = if File.exist?("/app/config/application.rb") || (defined?(Railwork::VFS) && Railwork::VFS.exist?("/app/config/application.rb"))
           "/app/config/application.rb"
         else
           File.expand_path("application.rb", __dir__)
         end

src = Railwork::RackBridge.read_app_file(app_rb)
raise "Missing #{app_rb}" unless src

eval(src, TOPLEVEL_BINDING, app_rb, 1)
