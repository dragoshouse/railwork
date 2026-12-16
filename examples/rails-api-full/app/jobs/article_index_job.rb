# frozen_string_literal: true

class ArticleIndexJob
  attr_reader :job_id, :queue_name, :arguments

  def self.perform_later(article_id, title)
    job = new(article_id, title)
    ActiveJob::QueueAdapters::RailworkAdapter.new.enqueue(job)
    job
  end

  def initialize(article_id = nil, title = nil)
    @job_id = "job-#{article_id}-#{Time.now.to_i}"
    @queue_name = "default"
    @arguments = [article_id, title]
  end

  def perform(article_id, title)
    raise ArgumentError, "article ID required" unless article_id.is_a?(Integer) && article_id.positive?

    cache = RailsApiFull.cache
    cache.write("indexed:article:#{article_id}", { "id" => article_id, "title" => title, "indexed" => true }, expires_in: 300)
    { "indexed" => article_id, "title" => title }
  end
end
