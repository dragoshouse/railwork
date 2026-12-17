# frozen_string_literal: true
Gem::Specification.new do |s|
  s.name = "railwork-firebase"
  s.version = "0.3.0.alpha.1"
  s.authors = ["Railwork Contributors"]
  s.summary = "Railwork firebase adapter"
  s.license = "MIT"
  s.homepage = "https://github.com/dragoshouse/railwork"
  s.required_ruby_version = ">= 3.3"
  s.files = Dir.glob("lib/**/*.rb", base: __dir__)
  s.add_dependency "railwork", "= 0.3.0.alpha.1"
end
