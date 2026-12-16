# frozen_string_literal: true

require "base64"
require "json"
require "openssl"

module RailsApiFull
  class PrimitivesController
    SECRET_SALT = "railwork-salt-v2"

    def self.derive_key(secret)
      OpenSSL::PKCS5.pbkdf2_hmac(secret.to_s, SECRET_SALT, 1000, 32, "SHA256")
    end

    def self.encrypt(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      key = derive_key(payload["secret"] || "railwork-dev-secret-key")
      iv = OpenSSL::Random.random_bytes(12)
      cipher = OpenSSL::Cipher.new("aes-256-gcm")
      cipher.encrypt
      cipher.key = key
      cipher.iv = iv
      cipher.auth_data = "railwork-cookie"
      ct = cipher.update(payload.fetch("plaintext").to_s) + cipher.final
      tag = cipher.auth_tag
      mac = OpenSSL::HMAC.hexdigest("SHA256", key, iv + ct + tag)
      token = [
        Base64.strict_encode64(iv),
        Base64.strict_encode64(ct),
        Base64.strict_encode64(tag),
        mac,
      ].join("--")
      [200, { "content-type" => "application/json", "set-cookie" => "rw_session=#{token}; Path=/; HttpOnly" }, [JSON.generate({ "token" => token })]]
    end

    def self.decrypt(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      key = derive_key(payload["secret"] || "railwork-dev-secret-key")
      iv_b, ct_b, tag_b, mac = payload.fetch("token").to_s.split("--", 4)
      iv = Base64.strict_decode64(iv_b)
      ct = Base64.strict_decode64(ct_b)
      tag = Base64.strict_decode64(tag_b)
      expected = OpenSSL::HMAC.hexdigest("SHA256", key, iv + ct + tag)
      raise "HMAC mismatch" unless OpenSSL.fixed_length_secure_compare(expected, mac)

      cipher = OpenSSL::Cipher.new("aes-256-gcm")
      cipher.decrypt
      cipher.key = key
      cipher.iv = iv
      cipher.auth_tag = tag
      cipher.auth_data = "railwork-cookie"
      pt = cipher.update(ct) + cipher.final
      [200, { "content-type" => "application/json" }, [JSON.generate({ "plaintext" => pt })]]
    end

    def self.cache_write(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      key = payload.fetch("key").to_s
      val = payload.fetch("value")
      ttl = (payload["ttl"] || 120).to_i
      RailsApiFull.cache.write(key, val, expires_in: ttl)
      [200, { "content-type" => "application/json" }, [JSON.generate({ "ok" => true, "key" => key })]]
    end

    def self.cache_read(_env, key)
      val = RailsApiFull.cache.read(key)
      return [404, { "content-type" => "application/json" }, ['{"error":"cache_miss"}']] if val.nil?

      [200, { "content-type" => "application/json" }, [JSON.generate({ "key" => key, "value" => val })]]
    end

    def self.enqueue(env)
      payload = JSON.parse(RailsApiFull.read_body(env))
      job = ArticleIndexJob.perform_later(payload.fetch("article_id"), payload.fetch("title"))
      [202, { "content-type" => "application/json" }, [JSON.generate({ "queued" => true, "job_id" => job.job_id, "queue" => job.queue_name })]]
    end
  end
end
