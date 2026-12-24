# frozen_string_literal: true

require "minitest/autorun"
require "json"
$LOAD_PATH.unshift(File.expand_path("../lib", __dir__), File.expand_path("../../railwork/lib", __dir__))

module ActiveRecord
  class TransactionIsolationError < StandardError; end
  module ConnectionAdapters
    class AbstractAdapter
      def self.build_read_query_regexp(*) = /\ASELECT/i
      def initialize(*); end
      def verified!; end
    end
  end
end

require "active_record/connection_adapters/railwork_d1_adapter"

class D1OutcomesAndBatchTest < Minitest::Test
  def setup
    @calls = 0
    @next_response = nil
    @client = Railwork::D1.connect("DB")
    test_obj = self
    @original_exec = Railwork::D1.method(:exec_frame) if Railwork::D1.respond_to?(:exec_frame)
    Railwork::D1.define_singleton_method(:exec_frame) do |_frame|
      test_obj.record_and_respond
    end
  end

  def teardown
    if @original_exec
      Railwork::D1.define_singleton_method(:exec_frame, @original_exec)
    else
      Railwork::D1.singleton_class.remove_method(:exec_frame) if Railwork::D1.respond_to?(:exec_frame)
    end
  end

  def record_and_respond
    @calls += 1
    @next_response
  end

  def pack_structured_error(phase, cause, code, message)
    [2, phase, cause, code.bytesize].pack("CCCC") + code.b + [message.bytesize].pack("v") + message.b
  end

  def test_pre_dispatch_precision_error_makes_zero_calls
    err = assert_raises(Railwork::D1::PrecisionError) do
      @client.execute("INSERT INTO samples VALUES (?)", 9_007_199_254_740_993)
    end
    assert_equal :before_dispatch, err.phase
    assert_equal :precision, err.cause_category
    assert err.before_dispatch?
    assert err.safe_to_retry?
    refute err.execution_confirmed?
    assert_nil err.write_committed?
    assert_equal 0, @calls
  end

  def test_confirmed_rollback_is_distinct_and_sanitized
    canary = "RAW_DB_SECRET_R1"
    @next_response = pack_structured_error(2, 4, "d1.confirmed_rollback.constraint", canary)
    err = assert_raises(Railwork::D1::RollbackError) { @client.execute("INSERT INTO t VALUES (1)") }
    assert_equal :confirmed_rollback, err.phase
    assert_equal :constraint, err.cause_category
    assert err.confirmed_rollback?
    assert err.safe_to_retry?
    refute err.execution_confirmed?
    assert_nil err.write_committed?
    refute_includes err.message, canary
    refute_includes err.inspect, canary
    assert_equal 1, @calls
  end

  def test_outcome_unknown_is_conservative_and_sanitized
    canary = "RAW_DB_TIMEOUT_R2"
    @next_response = pack_structured_error(3, 7, "d1.outcome_unknown.provider", canary)
    err = assert_raises(Railwork::D1::OutcomeUnknown) { @client.query("INSERT INTO t VALUES (1)") }
    assert_equal :outcome_unknown, err.phase
    assert_equal :provider, err.cause_category
    assert err.outcome_unknown?
    refute err.safe_to_retry?
    refute err.execution_confirmed?
    assert_nil err.write_committed?
    refute_includes err.message, canary
    assert_equal 1, @calls
  end

  def test_result_unavailable_preserves_precision_and_result_limit_causes
    @next_response = pack_structured_error(4, 3, "d1.result_unavailable.precision", "LEAKED_DETAIL")
    err = assert_raises(Railwork::D1::ResultUnavailable) do
      @client.query("INSERT INTO samples VALUES ('committed') RETURNING 9007199254740993 AS risky")
    end
    assert_equal :result_unavailable, err.phase
    assert_equal :precision, err.cause_category
    assert err.result_unavailable?
    assert err.execution_confirmed?
    assert_nil err.write_committed?
    refute err.safe_to_retry?
    refute_includes err.message, "LEAKED_DETAIL"
    assert_equal 1, @calls

    @next_response = pack_structured_error(4, 5, "d1.result_unavailable.result_limit", "LEAKED_SIZE")
    err2 = assert_raises(Railwork::D1::ResultUnavailable) { @client.query("SELECT * FROM big") }
    assert_equal :result_limit, err2.cause_category
    assert err2.execution_confirmed?
    assert_nil err2.write_committed?
    refute_includes err2.message, "LEAKED_SIZE"
  end

  def test_legacy_host_error_frame_is_sanitized_and_classified
    canary = "LEGACY_PROVIDER_CANARY_99"
    msg = "RW_D1_RESULT_UNAVAILABLE: RW_D1_PRECISION: #{canary}"
    @next_response = [0, msg.bytesize].pack("Cv") + msg.b
    err = assert_raises(Railwork::D1::ResultUnavailable) { @client.query("SELECT 1") }
    assert_equal :precision, err.cause_category
    refute_includes err.message, canary

    msg2 = "RW_D1_OUTCOME_UNKNOWN: #{canary}"
    @next_response = [0, msg2.bytesize].pack("Cv") + msg2.b
    err2 = assert_raises(Railwork::D1::OutcomeUnknown) { @client.query("SELECT 1") }
    refute_includes err2.message, canary
  end

  def test_batch_results_decodes_ordered_rowsets_and_metadata
    meta = JSON.generate([
      { "changes" => 0, "last_row_id" => nil, "rows_read" => 1, "rows_written" => 0, "duration_ms" => 0.2 },
      { "changes" => 0, "last_row_id" => nil, "rows_read" => 0, "rows_written" => 0, "duration_ms" => nil },
      { "changes" => 1, "last_row_id" => 9, "rows_read" => 1, "rows_written" => 1, "duration_ms" => 0.4 },
    ])
    rs1 = [1, 1].pack("vv") + "n".b + [1].pack("V") + [1, 8, 11].pack("CVq<")
    rs2 = [0, 0].pack("vV")
    rs3 = [2, 1].pack("vv") + "t".b + [1].pack("v") + "b".b + [1].pack("V") +
          [3, 5].pack("CV") + "José".b + [4, 2].pack("CV") + "\x00\xFF".b
    @next_response = [1, 1, 0, 0, 0, meta.bytesize].pack("CVq<vVV") + meta.b + [3].pack("v") + rs1 + rs2 + rs3

    res = @client.batch_results(
      @client.prepare("SELECT 11 AS n"),
      @client.prepare("SELECT * FROM empty_tbl"),
      @client.prepare("INSERT INTO t VALUES ('José') RETURNING t, b")
    )
    assert_equal 3, res.results.length
    assert_equal ["n"], res.results[0].columns
    assert_equal [[11]], res.results[0].rows
    assert_equal 1, res.results[0].rows_read
    assert_equal [], res.results[1].columns
    assert_equal [], res.results[1].rows
    assert_nil res.results[1].duration_ms
    assert_equal ["t", "b"], res.results[2].columns
    assert_equal [["José", "\x00\xFF".b]], res.results[2].rows
    assert_equal Encoding::UTF_8, res.results[2].rows[0][0].encoding
    assert_equal Encoding::ASCII_8BIT, res.results[2].rows[0][1].encoding
    assert_equal 9, res.results[2].last_row_id
    assert_equal 1, @calls
  end

  def test_batch_validates_all_statements_before_dispatch
    other = Railwork::D1.connect("OTHER")
    assert_raises(ArgumentError) { @client.batch_results(@client.prepare("SELECT 1"), other.prepare("SELECT 2")) }
    assert_raises(Railwork::D1::PrecisionError) do
      @client.batch_results(@client.prepare("SELECT 1"), @client.prepare("INSERT INTO t VALUES (?)").bind(2**53))
    end
    assert_equal 0, @calls
  end

  def test_nil_response_raises_outcome_unknown
    @next_response = nil
    err = assert_raises(Railwork::D1::OutcomeUnknown) { @client.execute("INSERT INTO t VALUES (1)") }
    assert_equal :outcome_unknown, err.phase
    assert_equal :protocol, err.cause_category
    assert_equal 1, @calls
  end
end
