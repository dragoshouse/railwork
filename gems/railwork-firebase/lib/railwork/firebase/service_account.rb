# frozen_string_literal: true

require "json"
require "openssl"
require "railwork/firebase/auth"

module Railwork
  module Firebase
    # Zero-gRPC Google OAuth2 Service Account JWT assertion minter using native
    # OpenSSL::PKey::RSA#sign ("SHA256" -> host_crypto_op alg=7 RS256_SIGN) and
    # Railwork::KV access token caching.
    class ServiceAccount
      DEFAULT_TOKEN_URI = "https://oauth2.googleapis.com/token"
      DEFAULT_SCOPE = "https://www.googleapis.com/auth/datastore https://www.googleapis.com/auth/firebase.database"

      attr_reader :project_id, :client_email

      def initialize(credentials_json_or_hash, scope: DEFAULT_SCOPE)
        creds = credentials_json_or_hash.is_a?(String) ? JSON.parse(credentials_json_or_hash) : credentials_json_or_hash
        @project_id = creds.fetch("project_id").to_s
        @client_email = creds.fetch("client_email").to_s
        @private_key_pem = creds.fetch("private_key").to_s
        @token_uri = (creds["token_uri"] || DEFAULT_TOKEN_URI).to_s
        @scope = scope.to_s
      end

      def access_token(now: Time.now.to_i)
        cache_key = "railwork:firebase:token:#{@client_email}:#{OpenSSL::Digest::SHA256.hexdigest(@scope)[0, 12]}"
        cached = Railwork::KV.get(cache_key)
        return cached if cached && !cached.empty?

        jwt = sign_assertion(now: now)
        form = "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=#{jwt}"
        hdrs = [["content-type", "application/x-www-form-urlencoded"]]
        status, _rh, body = Railwork::HTTP.fetch("POST", @token_uri, hdrs, form)
        raise AuthError, "OAuth2 token exchange failed (#{status}): #{body}" unless status.between?(200, 299)

        data = JSON.parse(body)
        token = data.fetch("access_token").to_s
        ttl = [(data["expires_in"] || 3600).to_i - 60, 60].max
        Railwork::KV.put(cache_key, token, ttl)
        token
      end

      def sign_assertion(now: Time.now.to_i)
        header = Base64Url.encode(JSON.generate({ "alg" => "RS256", "typ" => "JWT" }))
        claims = Base64Url.encode(JSON.generate({
          "iss" => @client_email,
          "scope" => @scope,
          "aud" => @token_uri,
          "iat" => now,
          "exp" => now + 3600,
        }))
        signing_input = "#{header}.#{claims}"
        rsa = OpenSSL::PKey::RSA.new(@private_key_pem)
        sig = rsa.sign("SHA256", signing_input)
        "#{signing_input}.#{Base64Url.encode(sig)}"
      end
    end
  end
end
