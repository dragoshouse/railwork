# frozen_string_literal: true

# Exercise the Ruby half of the same golden D1 frames as the JS host.
$LOAD_PATH.unshift(File.expand_path("../lib", __dir__), File.expand_path("../../railwork/lib", __dir__))

module ActiveRecord
  class TransactionIsolationError < StandardError; end
  module ConnectionAdapters
    class AbstractAdapter
      def self.build_read_query_regexp(*) = /\ASELECT/i
    end
  end
end

require "active_record/connection_adapters/railwork_d1_adapter"

adapter = ActiveRecord::ConnectionAdapters::RailworkD1Adapter.allocate
adapter.instance_variable_set(:@config, { binding: "DB" })

wire = adapter.send(:encode_frame, 1, [["SELECT 1", []]])
raise "D1 request drifted from v0.1" unless wire.unpack1("H*") == "0244420101000800000053454c45435420310000"

response = ["01020000000300000000000000000000000000"].pack("H*")
result = adapter.send(:decode_frame, response)
raise "D1 response drifted from v0.1" unless result.changes == 2 && result.last_row_id == 3 && result.rows.empty?

begin
  adapter.send(:decode_frame, response.byteslice(0, response.bytesize - 1))
  raise "truncated response was accepted"
rescue Railwork::D1::Error
  nil
end

adapter.begin_db_transaction
begin
  adapter.begin_db_transaction
  raise "nested D1 transaction was accepted"
rescue Railwork::D1BatchIsolationError
  nil
ensure
  adapter.rollback_db_transaction
end

puts "Ruby D1 compatibility and transaction isolation: 4 checks passed"
