# frozen_string_literal: true

require "json"

module Railwork
  # Rack middleware handling edge queue consumer HTTP callbacks at `/_railwork/queue`.
  class QueueMiddleware
    QUEUE_PATH = "/_railwork/queue"

    class << self
      attr_accessor :consumer
    end

    def initialize(app)
      @app = app
    end

    def call(env)
      if env["REQUEST_METHOD"] == "POST" && env["PATH_INFO"] == QUEUE_PATH
        return handle_queue_invocation(env)
      end

      @app.call(env)
    end

    private

    def handle_queue_invocation(env)
      raw = env["rack.input"].respond_to?(:read) ? env["rack.input"].read.to_s : env["rack.input"].to_s
      payload = JSON.parse(raw)
      messages = payload.is_a?(Hash) && payload.key?("messages") ? Array(payload["messages"]) : [payload]
      results = messages.map { |msg| dispatch_job(msg) }
      body = JSON.generate({ "ok" => true, "processed" => results.length, "results" => results })
      [200, { "content-type" => "application/json; charset=utf-8" }, [body]]
    rescue StandardError => e
      err = JSON.generate({ "ok" => false, "error" => "#{e.class}: #{e.message}" })
      [500, { "content-type" => "application/json; charset=utf-8" }, [err]]
    end

    def dispatch_job(msg)
      job_data = msg.is_a?(Hash) && msg.key?("body") ? msg["body"] : msg
      job_data = JSON.parse(job_data) if job_data.is_a?(String)
      if defined?(ActiveJob::Base) && ActiveJob::Base.respond_to?(:execute)
        ActiveJob::Base.execute(job_data)
        { "job_class" => job_data["job_class"], "status" => "executed" }
      elsif self.class.consumer
        self.class.consumer.call(job_data)
      elsif job_data.is_a?(Hash) && job_data["job_class"]
        klass = Object.const_get(job_data["job_class"])
        args = Array(job_data["arguments"])
        res = klass.new.perform(*args)
        { "job_class" => job_data["job_class"], "result" => res }
      else
        { "status" => "ignored" }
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
