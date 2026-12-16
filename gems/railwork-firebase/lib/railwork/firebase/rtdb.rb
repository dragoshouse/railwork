# frozen_string_literal: true

require "json"

module Railwork
  module Firebase
    class RTDBError < StandardError; end

    # Zero-gRPC Firebase Realtime Database REST API client over Railwork::HTTP.
    class RTDB
      attr_reader :base_url

      def initialize(database_url: nil, service_account: nil, auth_token: nil)
        emu = ENV["FIREBASE_DATABASE_EMULATOR_HOST"]
        @base_url = (database_url || (emu && !emu.empty? ? "http://#{emu}" : "")).sub(%r{/\z}, "")
        @service_account = service_account
        @auth_token = auth_token
      end

      def get(path) = request("GET", path)
      def set(path, value) = request("PUT", path, value)
      def push(path, value) = request("POST", path, value)
      def update(path, hash) = request("PATCH", path, hash)
      def delete(path) = request("DELETE", path)

      private

      def request(method, path, body_obj = nil)
        clean = path.sub(%r{\A/}, "").sub(/\.json\z/, "")
        url = +"#{@base_url}/#{clean}.json"
        token = @auth_token || @service_account&.access_token
        url << "?access_token=#{token}" if token && !token.empty?

        hdrs = [["accept", "application/json"]]
        payload = ""
        unless body_obj.nil?
          hdrs << ["content-type", "application/json"]
          payload = JSON.generate(body_obj)
        end
        status, _rh, raw = Railwork::HTTP.fetch(method, url, hdrs, payload)
        raise RTDBError, "RTDB #{method} #{url} -> #{status}: #{raw}" unless status.between?(200, 299)

        raw.empty? || raw == "null" ? nil : JSON.parse(raw)
      end
    end
  end
end
