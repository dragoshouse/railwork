# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/active_job/queue_adapters/railwork_adapter"

module Railwork
  module Queue
    class << self
      attr_accessor :accept, :calls

      def send(*args)
        calls << args
        accept
      end
    end
  end
end

class BackgroundTest < Minitest::Test
  Job = Struct.new(:queue_name, :job_id, :arguments)

  def setup
    @saved_schedules = Railwork::QueueRunner.instance_variable_get(:@schedules)
    Railwork::QueueRunner.instance_variable_set(:@schedules, nil)
    Railwork::Queue.calls = []
    Railwork::Queue.accept = false
    @adapter = ActiveJob::QueueAdapters::RailworkAdapter.new
  end

  def teardown
    Railwork::QueueRunner.instance_variable_set(:@schedules, @saved_schedules)
  end

  def test_missing_queue_cannot_silently_accept_a_job
    assert_raises(Railwork::Queue::EnqueueError) { @adapter.enqueue(Job.new("mail", "job", [])) }
    assert_equal "mail", Railwork::Queue.calls.fetch(0).fetch(0)
    assert_equal 1, Railwork::Queue.calls.length
  end

  def test_accepted_job_keeps_existing_payload
    Railwork::Queue.accept = true
    assert_equal true, @adapter.enqueue(Job.new("mail", "job", [42]))
    assert_equal [42], JSON.parse(Railwork::Queue.calls.fetch(0).fetch(1)).fetch("arguments")
  end

  def test_unsupported_delayed_enqueue_fails_before_send
    assert_raises(NotImplementedError) { @adapter.enqueue_at(Job.new("mail", "job", []), Time.now.to_f + 60) }
    assert_empty Railwork::Queue.calls
  end

  def test_scheduled_event_dispatch_is_exact_and_per_event
    cron = "0 0 * * *"
    seen = []
    Railwork::QueueRunner.register_schedule(cron) { |event| seen << event }
    first = { "type" => "scheduled", "cron" => cron, "scheduled_time" => 123 }
    assert_equal [200, "ok"], Railwork::QueueRunner.run(JSON.generate(first))
    assert_equal [{ cron: cron, scheduled_time: 123 }], seen
    assert seen.fetch(0).frozen?
    assert seen.fetch(0).fetch(:cron).frozen?
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(first.merge("scheduled_time" => "invalid"))).first
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(first.merge("cron" => "* * * * *"))).first
    # A queue message's nested payload cannot select the cron execution path.
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(type: "job", body: JSON.generate(first))).first
    assert_equal 1, seen.length
  end

  def test_scheduled_event_is_noop_when_no_schedules_are_registered
    valid = { "type" => "scheduled", "cron" => "*/5 * * * *", "scheduled_time" => 1_700_000_000_000 }
    assert_equal [200, "no scheduled handlers registered"], Railwork::QueueRunner.run(JSON.generate(valid))
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(valid.merge("scheduled_time" => "invalid"))).first
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(valid.merge("scheduled_time" => -1))).first
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(valid.merge("cron" => 123))).first
    assert_equal 500, Railwork::QueueRunner.run(JSON.generate(type: "job", body: JSON.generate(valid))).first
  end
end
