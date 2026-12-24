# frozen_string_literal: true

require "json"

module Railwork
  module Queue
    class EnqueueError < StandardError; end
  end
  # Called only by the dedicated internal Wasm queue export, never by Rack.
  module QueueRunner
    class << self
      attr_accessor :consumer

      def register_schedule(cron, &handler)
        unless cron.is_a?(String) && !cron.empty? && handler
          raise ArgumentError, "expected a cron expression and handler"
        end
        @schedules ||= {}
        raise ArgumentError, "schedule already registered" if @schedules.key?(cron)

        @schedules[cron.dup.freeze] = handler
      end

      def run(payload)
        event = JSON.parse(payload)
        if event.is_a?(Hash)
          return run_schedule(event) if event["type"] == "scheduled"
          event = event["body"] if event["type"] == "job"
        end
        job = event.is_a?(String) ? JSON.parse(event) : event
        unless job.is_a?(Hash) && job["job_class"].is_a?(String)
          return [500, "invalid job payload"]
        end

        if consumer
          consumer.call(job)
        elsif defined?(ActiveJob::Base) && ActiveJob::Base.respond_to?(:execute)
          ActiveJob::Base.execute(job)
        else
          return [500, "no job consumer configured"]
        end
        [200, "ok"]
      rescue StandardError => e
        [500, "background handler failed (#{e.class})"]
      end

      private

      def run_schedule(event)
        cron, time = event.values_at("cron", "scheduled_time")
        return [500, "invalid scheduled event"] unless cron.is_a?(String) && time.is_a?(Integer) && time >= 0
        return [200, "no scheduled handlers registered"] if @schedules.nil? || @schedules.empty?

        handler = @schedules.fetch(cron, nil)
        return [500, "unconfigured scheduled event"] unless handler

        handler.call({ cron: cron.freeze, scheduled_time: time }.freeze)
        [200, "ok"]
      end
    end
  end
end

module ActiveJob
  module QueueAdapters
    class RailworkAdapter
      def enqueue(job)
        payload = serialize_job(job)
        queue_name = job.respond_to?(:queue_name) ? job.queue_name.to_s : "default"
        accepted = Railwork::Queue.singleton_methods(false).include?(:send) && Railwork::Queue.send(queue_name, payload)
        raise Railwork::Queue::EnqueueError, "queue unavailable or delivery failed" unless accepted

        true
      end

      def enqueue_at(_job, _timestamp)
        raise NotImplementedError, "delayed ActiveJob enqueue is not supported"
      end

      private

      def serialize_job(job)
        data = if job.respond_to?(:serialize)
                 job.serialize
               else
                 {
                   "job_class" => job.class.name,
                   "job_id" => job.respond_to?(:job_id) ? job.job_id : nil,
                   "queue_name" => job.respond_to?(:queue_name) ? job.queue_name : "default",
                   "arguments" => job.respond_to?(:arguments) ? job.arguments : [],
                 }
               end

        JSON.generate(data)
      end
    end
  end
end
