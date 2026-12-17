# frozen_string_literal: true
require "railwork_d1"
require "json"

run(lambda do |env|
  row = if env["REQUEST_METHOD"] == "GET" && env["PATH_INFO"] == "/books/1"
    Railwork::D1.connect.prepare("SELECT title FROM books WHERE id = ?").bind(1).all.rows.first
  end
  [row ? 200 : 404, { "content-type" => "application/json" }, [JSON.generate(row ? { title: row.first } : { error: "not found" })]]
end)
