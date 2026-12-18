# frozen_string_literal: true

require "json"

module Railwork
  module KV
    class Error < StandardError; end unless const_defined?(:Error, false)
    class ConfigurationError < Error; end unless const_defined?(:ConfigurationError, false)
    class ProviderError < Error; end unless const_defined?(:ProviderError, false)
  end

  module KVStoreHelpers
    module_function

    def encode_entry(value, expires_in: nil)
      exp = expires_in ? (Time.now.to_f + expires_in.to_f) : nil
      JSON.generate({ "v" => value, "exp" => exp })
    end

    def decode_entry(raw)
      return nil if raw.nil?

      parsed = JSON.parse(raw)
      exp = parsed["exp"]
      if exp && Time.now.to_f > exp.to_f
        return nil
      end
      parsed["v"]
    rescue JSON::ParserError
      raw
    end
  end
end

if defined?(ActiveSupport::Cache::Store)
  module ActiveSupport
    module Cache
      class RailworkStore < Store
        def initialize(options = nil)
          super(options)
          @namespace = (options && options[:namespace]) ? "#{options[:namespace]}:" : ""
        end

        def increment(name, amount = 1, options = nil)
          val = read(name, options).to_i + amount.to_i
          write(name, val, options)
          val
        end

        def decrement(name, amount = 1, options = nil)
          increment(name, -amount.to_i, options)
        end

        private

        def kv_key(key)
          "#{@namespace}#{key}"
        end

        def read_entry(key, **_options)
          raw = Railwork::KV.get(kv_key(key))
          return nil if raw.nil?

          val = Railwork::KVStoreHelpers.decode_entry(raw)
          return nil if val.nil?

          ActiveSupport::Cache::Entry.new(val)
        end

        def write_entry(key, entry, **options)
          ttl = (options[:expires_in] || @options[:expires_in]).to_i
          payload = Railwork::KVStoreHelpers.encode_entry(entry.value, expires_in: ttl.positive? ? ttl : nil)
          Railwork::KV.put(kv_key(key), payload, ttl.positive? ? ttl : 0)
        end

        def delete_entry(key, **_options)
          Railwork::KV.delete(kv_key(key))
        end
      end
    end
  end
else
  module ActiveSupport
    module Cache
      class RailworkStore
        def initialize(options = {})
          @namespace = options[:namespace] ? "#{options[:namespace]}:" : ""
        end

        def read(key, _options = nil)
          Railwork::KVStoreHelpers.decode_entry(Railwork::KV.get("#{@namespace}#{key}"))
        end

        def write(key, value, options = {})
          ttl = options[:expires_in].to_i
          payload = Railwork::KVStoreHelpers.encode_entry(value, expires_in: ttl.positive? ? ttl : nil)
          Railwork::KV.put("#{@namespace}#{key}", payload, ttl.positive? ? ttl : 0)
        end

        def fetch(key, options = {})
          existing = read(key, options)
          return existing unless existing.nil?

          val = yield
          write(key, val, options)
          val
        end

        def delete(key, _options = nil)
          Railwork::KV.delete("#{@namespace}#{key}")
        end

        def exist?(key, options = nil)
          !read(key, options).nil?
        end

        def increment(key, amount = 1, options = {})
          val = read(key).to_i + amount.to_i
          write(key, val, options)
          val
        end

        def decrement(key, amount = 1, options = {})
          increment(key, -amount.to_i, options)
        end
      end
    end
  end
end
