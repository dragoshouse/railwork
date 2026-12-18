# frozen_string_literal: true

# Native Active Record integration only. The emitted example is Rack, not a full Rails boot.
gem "activerecord", "= 8.0.5.1"
require "active_record"
require "active_record/connection_adapters/abstract_adapter"
require "minitest/autorun"

$LOAD_PATH.unshift(File.expand_path("../../railwork/lib", __dir__), File.expand_path("../lib", __dir__))
require "active_record/connection_adapters/railwork_d1_adapter"

ActiveRecord::ConnectionAdapters.register(
  "railwork_d1", "ActiveRecord::ConnectionAdapters::RailworkD1Adapter",
  "active_record/connection_adapters/railwork_d1_adapter"
)

class NativeActiveRecordD1OutcomesTest < Minitest::Test
  def setup
    @calls = []
    calls = @calls
    Railwork::D1.define_singleton_method(:exec_frame) do |frame|
      calls << frame.getbyte(1 + frame.getbyte(0))
      Thread.current[:railwork_fixture_frame]
    end
    ActiveRecord::Base.establish_connection(adapter: "railwork_d1", binding: "DB")
  end

  def teardown
    ActiveRecord::Base.remove_connection
    Thread.current[:railwork_fixture_frame] = nil
  end

  def fault(phase, cause, code)
    code = code.b
    Thread.current[:railwork_fixture_frame] = [2, phase, cause, code.bytesize].pack("C4") + code + [0].pack("v")
  end

  def test_query_preserves_typed_cause_and_machine_code
    assert_equal "8.0.5.1", ActiveRecord::VERSION::STRING
    fault(3, 6, "d1.outcome_unknown.protocol")
    error = assert_raises(ActiveRecord::StatementInvalid) do
      ActiveRecord::Base.with_connection { |db| db.exec_query("SELECT 1") }
    end
    assert_instance_of Railwork::D1::OutcomeUnknown, error.cause
    assert_equal :outcome_unknown, error.cause.phase
    assert_equal :protocol, error.cause.cause_category
    assert_equal "d1.outcome_unknown.protocol", error.cause.code
    refute error.cause.safe_to_retry?
    refute error.cause.execution_confirmed?
    assert_equal [8], @calls
  end

  def test_acknowledged_read_is_not_evidence_of_a_write
    fault(4, 3, "d1.result_unavailable.precision")
    error = assert_raises(ActiveRecord::StatementInvalid) do
      ActiveRecord::Base.with_connection { |db| db.exec_query("SELECT 9007199254740992") }
    end
    assert_instance_of Railwork::D1::ResultUnavailable, error.cause
    assert_equal "d1.result_unavailable.precision", error.cause.code
    assert error.cause.execution_confirmed?
    assert_nil error.cause.write_committed?
    refute error.cause.safe_to_retry?
    assert_equal [8], @calls
  end

  def test_acknowledged_batch_without_mutation_evidence
    fault(4, 5, "d1.result_unavailable.result_limit")
    error = assert_raises(Railwork::D1::ResultUnavailable) do
      ActiveRecord::Base.with_connection do |db|
        db.begin_db_transaction
        db.execute("UPDATE items SET title = 'fixture' WHERE 1 = 0")
        db.commit_db_transaction
      end
    end
    assert_equal "d1.result_unavailable.result_limit", error.code
    assert error.execution_confirmed?
    assert_nil error.write_committed?
    refute error.safe_to_retry?
    assert_equal [10], @calls
  end
end
