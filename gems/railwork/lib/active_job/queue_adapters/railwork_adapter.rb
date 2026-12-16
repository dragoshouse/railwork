# frozen_string_literal: true

require "json"

module Railwork
  # Called only by the dedicated internal Wasm queue export, never by Rack.
  module QueueRunner
    class << self
      attr_accessor :consumer

      def run(payload)
        job = JSON.parse(payload)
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
        [500, "#{e.class}: #{e.message}"]
      end
    end
  end
end

module ActiveJob
  module QueueAdapters
    class RailworkAdapter
      def enqueue(job)
        payload = serialize_job(job, nil)
        queue_name = job.respond_to?(:queue_name) ? job.queue_name.to_s : "default"
        Railwork::Queue.send(queue_name, payload)
      end

      def enqueue_at(job, timestamp)
        payload = serialize_job(job, timestamp)
        queue_name = job.respond_to?(:queue_name) ? job.queue_name.to_s : "default"
        Railwork::Queue.send(queue_name, payload)
      end

      private

      def serialize_job(job, scheduled_at)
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
        data["scheduled_at"] = scheduled_at if scheduled_at
        JSON.generate(data)
      end
    end
  end
end
