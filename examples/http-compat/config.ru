# frozen_string_literal: true

class RailworkHttpTestBody
  class << self
    attr_accessor :closed
  end
  self.closed = 0

  def each
    raise "body must not be enumerated for HEAD or an absent body status"
  end

  def close
    self.class.closed += 1
  end
end

run(lambda do |env|
  case env.fetch("PATH_INFO")
  when "/204", "/205", "/304"
    [env.fetch("PATH_INFO").delete_prefix("/").to_i, { "content-length" => "2" }, RailworkHttpTestBody.new]
  when "/head"
    [200, { "content-length" => "2" }, RailworkHttpTestBody.new]
  when "/closed"
    [200, { "content-type" => "text/plain" }, [RailworkHttpTestBody.closed.to_s]]
  when "/cookies"
    [200, { "set-cookie" => ["a=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT", "b=2"] }, ["ok"]]
  when "/binary"
    [200, { "content-type" => "application/octet-stream" }, [env.fetch("rack.input").read, "á"]]
  when "/oversized"
    [200, { "content-type" => "text/plain" }, ["12345", "67890"]]
  else
    [404, {}, ["missing"]]
  end
end)
