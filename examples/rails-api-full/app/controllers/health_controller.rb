# frozen_string_literal: true

require "json"

module RailsApiFull
  class HealthController
    def self.index(_env)
      rescued = begin
        raise "asyncify-probe"
      rescue StandardError => e
        e.message
      end
      body = JSON.generate({
        "status" => "ok",
        "runtime_env" => RailsApiFull.runtime_binding_check,
        "ruby" => RUBY_VERSION,
        "platform" => RUBY_PLATFORM,
        "asyncify_rescue" => rescued,
        "railwork_version" => Railwork::VERSION,
      })
      [200, { "content-type" => "application/json; charset=utf-8" }, [body]]
    end

    def self.d1(env)
      response = Railwork::D1.exec_frame(RailsApiFull.read_body(env))
      raise Railwork::D1::Error, "host_d1_exec returned an empty response" if response.nil?

      [200, { "content-type" => "application/octet-stream" }, [response]]
    end
  end
end
