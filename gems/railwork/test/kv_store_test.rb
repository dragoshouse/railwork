# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/active_support/cache/railwork_store"

class KvStoreTest < Minitest::Test
  def setup
    @data = {}
    @mode = :ok
    data = @data
    mode = -> { @mode }

    Railwork::KV.define_singleton_method(:get) do |key|
      case mode.call
      when :unconfigured then raise Railwork::KV::ConfigurationError, "Railwork KV binding is not configured"
      when :provider then raise Railwork::KV::ProviderError, "Railwork KV provider operation failed"
      else data[key]
      end
    end

    Railwork::KV.define_singleton_method(:put) do |key, value, _ttl = 0|
      case mode.call
      when :unconfigured then raise Railwork::KV::ConfigurationError, "Railwork KV binding is not configured"
      when :provider then raise Railwork::KV::ProviderError, "Railwork KV provider operation failed"
      else data[key] = value; true
      end
    end

    Railwork::KV.define_singleton_method(:delete) do |key|
      case mode.call
      when :unconfigured then raise Railwork::KV::ConfigurationError, "Railwork KV binding is not configured"
      when :provider then raise Railwork::KV::ProviderError, "Railwork KV provider operation failed"
      else data.delete(key); true
      end
    end

    @store = ActiveSupport::Cache::RailworkStore.new(namespace: "app")
  end

  def test_miss_hit_and_delete
    assert_nil @store.read("missing")
    refute @store.exist?("missing")
    assert_equal "computed", @store.fetch("item") { "computed" }
    assert_equal "computed", @store.read("item")
    assert @store.exist?("item")
    assert @store.delete("item")
    assert_nil @store.read("item")
  end

  def test_configuration_error_is_never_turned_into_miss
    @mode = :unconfigured
    assert_raises(Railwork::KV::ConfigurationError) { @store.read("k") }
    assert_raises(Railwork::KV::ConfigurationError) { @store.write("k", "v") }
    assert_raises(Railwork::KV::ConfigurationError) { @store.fetch("k") { "fallback" } }
    assert_raises(Railwork::KV::ConfigurationError) { @store.exist?("k") }
    assert_raises(Railwork::KV::ConfigurationError) { @store.delete("k") }
  end

  def test_provider_error_is_never_turned_into_miss
    @mode = :provider
    assert_raises(Railwork::KV::ProviderError) { @store.read("k") }
    assert_raises(Railwork::KV::ProviderError) { @store.write("k", "v") }
    assert_raises(Railwork::KV::ProviderError) { @store.fetch("k") { "fallback" } }
    assert_raises(Railwork::KV::ProviderError) { @store.exist?("k") }
    assert_raises(Railwork::KV::ProviderError) { @store.delete("k") }
  end
end
