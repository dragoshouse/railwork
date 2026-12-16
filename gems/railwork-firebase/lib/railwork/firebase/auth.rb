# frozen_string_literal: true

require "base64"
require "json"
require "openssl"

module Railwork
  module Firebase
    class AuthError < StandardError; end

    module Base64Url
      module_function

      def decode(str)
        s = str.to_s.tr("-_", "+/")
        pad = (4 - (s.bytesize % 4)) % 4
        Base64.decode64(s + ("=" * pad))
      end

      def encode(bytes)
        Base64.strict_encode64(bytes).tr("+/", "-_").delete("=")
      end
    end

    # Zero-gRPC Firebase ID token verifier using native OpenSSL::PKey::RSA
    # (host_crypto_op alg=8 RS256_VERIFY) and Google X.509 cert caching in Railwork::KV.
    class Auth
      GOOGLE_CERTS_URL = "https://www.googleapis.com/robot/v1/metadata/x509/securetoken@system.gserviceaccount.com"

      attr_reader :project_id, :certs_url

      def initialize(project_id:, certs_url: GOOGLE_CERTS_URL)
        @project_id = project_id.to_s
        @certs_url = certs_url.to_s
      end

      def verify_id_token(token, now: Time.now.to_i)
        parts = token.to_s.split(".")
        raise AuthError, "Malformed JWT" unless parts.length == 3

        header_b64, payload_b64, sig_b64 = parts
        header = JSON.parse(Base64Url.decode(header_b64))
        payload = JSON.parse(Base64Url.decode(payload_b64))
        sig = Base64Url.decode(sig_b64)

        raise AuthError, "Invalid JWT alg #{header['alg'].inspect}" unless header["alg"] == "RS256"

        kid = header["kid"].to_s
        raise AuthError, "Missing kid in JWT header" if kid.empty?

        certs = fetch_certs
        pem = certs[kid]
        if pem.nil?
          certs = fetch_certs(force_refresh: true)
          pem = certs[kid]
        end
        raise AuthError, "Unknown Firebase signing key kid=#{kid}" if pem.nil?

        rsa_pub = OpenSSL::PKey::RSA.new(pem)
        signing_input = "#{header_b64}.#{payload_b64}"
        raise AuthError, "Invalid JWT signature" unless rsa_pub.verify("SHA256", sig, signing_input)

        validate_claims!(payload, now)
        payload
      rescue JSON::ParserError => e
        raise AuthError, "Invalid JWT JSON: #{e.message}"
      rescue OpenSSL::OpenSSLError => e
        raise AuthError, "JWT crypto error: #{e.message}"
      end

      private

      def validate_claims!(payload, now)
        expected_iss = "https://securetoken.google.com/#{@project_id}"
        raise AuthError, "Invalid aud" unless payload["aud"] == @project_id
        raise AuthError, "Invalid iss" unless payload["iss"] == expected_iss
        raise AuthError, "Missing sub" if payload["sub"].to_s.empty?
        raise AuthError, "Token expired" unless payload["exp"].to_i > now
        raise AuthError, "Token issued in the future" if payload["iat"].to_i > (now + 300)
      end

      def fetch_certs(force_refresh: false)
        cache_key = "railwork:firebase:certs:#{@certs_url}"
        unless force_refresh
          cached = Railwork::KV.get(cache_key)
          return JSON.parse(cached) if cached && !cached.empty?
        end

        status, resp_headers, body = Railwork::HTTP.fetch("GET", @certs_url, [["accept", "application/json"]], "")
        raise AuthError, "Failed to fetch Firebase certs: HTTP #{status}" unless status.between?(200, 299)

        certs = JSON.parse(body)
        ttl = parse_max_age(resp_headers) || 3600
        Railwork::KV.put(cache_key, body, ttl)
        certs
      end

      def parse_max_age(headers)
        cc = headers.find { |k, _| k.to_s.downcase == "cache-control" }&.last.to_s
        m = cc.match(/max-age=(\d+)/i)
        m ? m[1].to_i : nil
      end
    end

    # Rack middleware verifying `Authorization: Bearer <token>` and populating
    # `env["firebase.user"]`.
    class AuthMiddleware
      def initialize(app, auth:, protect_prefixes: ["/firebase"])
        @app = app
        @auth = auth
        @protect_prefixes = Array(protect_prefixes)
      end

      def call(env)
        path = env["PATH_INFO"].to_s
        if @protect_prefixes.any? { |p| path.start_with?(p) }
          header = env["HTTP_AUTHORIZATION"].to_s
          unless header.start_with?("Bearer ")
            return unauthorized("Missing Bearer token")
          end
          token = header.sub(/\ABearer\s+/i, "").strip
          begin
            env["firebase.user"] = @auth.verify_id_token(token)
          rescue AuthError => e
            return unauthorized(e.message)
          end
        end
        @app.call(env)
      end

      private

      def unauthorized(msg)
        body = JSON.generate({ "error" => "unauthorized", "message" => msg })
        [401, { "content-type" => "application/json; charset=utf-8" }, [body]]
      end
    end
  end
end
