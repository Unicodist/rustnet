use rustnet::prelude::*;
use serde::Serialize;

const SUMMARIES: [&str; 10] =
    ["Freezing", "Bracing", "Chilly", "Cool", "Mild", "Warm", "Balmy", "Hot", "Sweltering", "Scorching"];

fn main() -> Result<()> {
    let builder = WebApplication::create_builder_with_args(std::env::args().skip(1));

    // Add services to the container with builder.services.

    let app = builder.build()?;

    // Configure the HTTP request pipeline.

    app.map_get("/weatherforecast", get_weather_forecast).with_name("GetWeatherForecast");

    app.run()
}

async fn get_weather_forecast() -> Result<Json<Vec<WeatherForecast>>> {
    let today = DateOnly::from_date_time(DateTime::now());
    let mut forecast = Vec::new();
    for day in 1..=5 {
        forecast.push(WeatherForecast::new(
            today.add_days(day)?,
            Random::shared().next_min_max(-20, 55)?,
            SUMMARIES[Random::shared().next_max(SUMMARIES.len() as i32)? as usize],
        )?);
    }
    Ok(Json(forecast))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WeatherForecast {
    date: String,
    temperature_c: i32,
    temperature_f: i32,
    summary: &'static str,
}

impl WeatherForecast {
    fn new(date: DateOnly, temperature_c: i32, summary: &'static str) -> Result<Self> {
        let temperature_f = 32 + (f64::from(temperature_c) / 0.5556) as i32;
        Ok(Self { date: date.to_string_format("yyyy-MM-dd")?, temperature_c, temperature_f, summary })
    }
}
