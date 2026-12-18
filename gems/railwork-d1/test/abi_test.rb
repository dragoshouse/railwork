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

# v0.4 modes 8..11 share the exact wire layout with v0.1..v0.3.1.
[8, 9, 10, 11].each do |mode|
  expected = format("024442%02x01000800000053454c45435420310000", mode)
  actual = adapter.send(:encode_frame, mode, [["SELECT 1", []]]).unpack1("H*")
  raise "D1 mode #{mode} request drifted" unless actual == expected
end

# v0.4 structured error frame (ok=2, phase=4 result_unavailable, cause=3 precision).
code = "d1.result_unavailable.precision"
msg = "LEAK_ME_NOT"
err_frame = [2, 4, 3, code.bytesize].pack("CCCC") + code.b + [msg.bytesize].pack("v") + msg.b
begin
  adapter.send(:decode_frame, err_frame)
  raise "structured error frame was accepted"
rescue Railwork::D1::ResultUnavailable => e
  raise "wrong cause" unless e.cause_category == :precision
  raise "message leaked" if e.message.include?(msg)
end

# v0.4 mode 11 golden batch rowset frame (1 rowset, 1 col "n", 1 row [11]).
mode11_wire = ["010100000000000000000000000000000000000100010001006e0100000001080000000b00000000000000"].pack("H*")
batch_res = adapter.send(:decode_frame, mode11_wire, expect_batch_rowsets: true)
raise "mode 11 rowset mismatch" unless batch_res.results.length == 1 && batch_res.results[0].columns == ["n"] && batch_res.results[0].rows == [[11]]

puts "Ruby D1 compatibility (v0.1..v0.4) and transaction isolation: 7 checks passed"
