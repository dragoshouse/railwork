# frozen_string_literal: true

require_relative "abi_test"

adapter = ActiveRecord::ConnectionAdapters::RailworkD1Adapter.allocate
def rejected
  yield
  raise "unsafe value was silently accepted"
rescue Railwork::D1::PrecisionError
  nil
end
[-(1 << 63), -(1 << 53) - 1, -(1 << 53), 1 << 53, (1 << 53) + 1, (1 << 63) - 1, 10**100].each do |value|
  rejected { adapter.send(:encode_param, value) }
end
[-((1 << 53) - 1), (1 << 53) - 1, 0].each do |value|
  tag, packed = adapter.send(:encode_param, value)
  raise "safe integer drifted" unless tag == 1 && packed.unpack1("q<") == value
end
[Float::INFINITY, Float::NAN, 2.0**53].each { |value| rejected { adapter.send(:encode_param, value) } }
["123.45000", "-000.000", 10**100].each do |value|
  text = Railwork::D1.exact_text(value)
  tag, payload = adapter.send(:encode_param, text)
  raise "exact textual value changed" unless tag == 3 && payload == value.to_s.b
end
raise "BLOB bytes changed" unless adapter.send(:encode_param, "\x00\xff".b) == [4, "\x00\xff".b]
raise "null tag changed" unless adapter.send(:encode_param, nil) == [0, "".b]
frame = [1, 0, 1 << 53, 0, 0].pack("CVq<vV")
begin
  adapter.send(:decode_frame, frame)
  raise "unsafe post-execution last_row_id was silently accepted"
rescue Railwork::D1::ResultUnavailable => e
  raise "expected result_unavailable phase" unless e.result_unavailable? && e.execution_confirmed? && !e.safe_to_retry?
  raise "expected precision cause" unless e.cause_category == :precision
end
puts "D1 numeric precision guards passed"
