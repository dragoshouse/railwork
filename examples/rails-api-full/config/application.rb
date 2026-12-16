# frozen_string_literal: true

require "railwork"

# Load full Rails 8 API stack when Rails gems are packed into the VFS,
# falling back cleanly to RailsApiFull's zero-dependency Rack router otherwise.
begin
  require "rails"
  require "active_model/railtie"
  require "active_job/railtie"
  require "active_record/railtie"
  require "action_controller/railtie"
rescue LoadError
  # Standalone lightweight mode still uses real RailworkPostgresqlAdapter,
  # Mongoid::Document, Railwork::Firebase::*, RailworkStore, and RailworkAdapter.
end

root = File.exist?("/app/config.ru") || (defined?(Railwork::VFS) && Railwork::VFS.exist?("/app/config.ru")) ? "/app" : File.expand_path("..", __dir__)

%w[
  config/initializers/railwork.rb
  db/migrate/001_create_articles.rb
  app/models/article.rb
  app/models/note.rb
  app/jobs/article_index_job.rb
  app/controllers/health_controller.rb
  app/controllers/articles_controller.rb
  app/controllers/notes_controller.rb
  app/controllers/firebase_controller.rb
  app/controllers/primitives_controller.rb
  config/routes.rb
].each do |rel|
  src = Railwork::RackBridge.read_app_file("#{root}/#{rel}")
  raise "Missing app file #{root}/#{rel}" unless src

  eval(src, TOPLEVEL_BINDING, "#{root}/#{rel}", 1)
end

module RailsApiFull
  def self.rack_app
    base = Router.new
    fb_wrapped = lambda do |env|
      auth = RailsApiFull.firebase_auth(env)
      Railwork::Firebase::AuthMiddleware.new(base, auth: auth, protect_prefixes: ["/firebase"]).call(env)
    end
    Railwork::QueueMiddleware.new(fb_wrapped)
  end
end
