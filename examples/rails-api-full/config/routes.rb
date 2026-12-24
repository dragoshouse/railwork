# frozen_string_literal: true

module RailsApiFull
  class Router
    def call(env)
      RailsApiFull.configure_clients!(env)
      method = env["REQUEST_METHOD"].to_s.upcase
      path = env["PATH_INFO"].to_s

      case [method, path]
      when ["GET", "/"], ["GET", "/health"]
        HealthController.index(env)
      when ["POST", "/__verify/d1-client"]
        HealthController.d1_client(env)
      when ["POST", "/__verify/d1"]
        HealthController.d1(env)
      when ["POST", "/__verify/enterprise/text-binary"]
        EnterpriseController.text_binary(env)
      when ["POST", "/__verify/enterprise/outcomes"]
        EnterpriseController.outcomes(env)
      when ["POST", "/__verify/enterprise/batch"]
        EnterpriseController.batch(env)
      when ["POST", "/__verify/enterprise/kv"]
        EnterpriseController.kv(env)
      when ["POST", "/__verify/enterprise/idempotency"]
        EnterpriseController.idempotency(env)
      when ["POST", "/__verify/enterprise/uncaught"]
        return EnterpriseController.uncaught(env)
      when ["POST", "/__verify/enterprise/runtime-checks"]
        EnterpriseController.runtime_checks(env)
      when ["GET", "/articles"]
        ArticlesController.index(env)
      when ["POST", "/articles"]
        ArticlesController.create(env)
      when ["GET", "/notes"]
        NotesController.index(env)
      when ["POST", "/notes"]
        NotesController.create(env)
      when ["GET", "/firebase/docs"]
        FirebaseController.index(env)
      when ["POST", "/firebase/docs"]
        FirebaseController.create(env)
      when ["POST", "/primitives/encrypt"]
        PrimitivesController.encrypt(env)
      when ["POST", "/primitives/decrypt"]
        PrimitivesController.decrypt(env)
      when ["POST", "/primitives/cache"]
        PrimitivesController.cache_write(env)
      when ["POST", "/primitives/enqueue"]
        PrimitivesController.enqueue(env)
      else
        dispatch_param_routes(method, path, env)
      end
    rescue StandardError => e
      raise if env["PATH_INFO"] == "/__verify/enterprise/uncaught"

      body = JSON.generate({ "error" => e.class.name, "message" => e.message })
      [500, { "content-type" => "application/json" }, [body]]
    end

    private

    def dispatch_param_routes(method, path, env)
      if (m = path.match(%r{\A/articles/(\d+)\z}))
        id = m[1]
        return ArticlesController.show(env, id) if method == "GET"
        return ArticlesController.update(env, id) if method == "PATCH" || method == "PUT"
        return ArticlesController.destroy(env, id) if method == "DELETE"
      elsif (m = path.match(%r{\A/notes/([^/]+)\z}))
        id = m[1]
        return NotesController.show(env, id) if method == "GET"
        return NotesController.destroy(env, id) if method == "DELETE"
      elsif (m = path.match(%r{\A/firebase/docs/([^/]+)\z}))
        return FirebaseController.show(env, m[1]) if method == "GET"
      elsif (m = path.match(%r{\A/primitives/cache/([^/]+)\z}))
        return PrimitivesController.cache_read(env, m[1]) if method == "GET"
      end
      [404, { "content-type" => "application/json" }, [JSON.generate({ "error" => "not_found", "path" => path })]]
    end
  end
end
