#!/usr/bin/env python3
"""A simulated market, as table panes: quotes, crypto, FX, an order book,
a trade blotter, positions, fundamentals and news, all from one price
model, so what is done
in one shows in the others (a buy in quotes fills in the blotter and
moves the positions); and the book's instrument as a candlestick chart
and a depth ladder, whose b and s place orders that fill as the price
reaches them.

    examples/market/market.py [TABLE[=PANE] ...]

TABLE is quotes, crypto, fx, book, trades, positions, fundamentals,
news, chart or ladder
(all of them when none is named). With =PANE it fills that pane;
without, it opens a pane of its own (a table, or a candles or ladder
pane). Run it inside an imux session (or with
IMUX_SESSION set). The prices are made up: a random walk each, nothing
fetched. See docs/table.md for the JSON lines a table takes.

Each table is a source as any program can be: it writes JSON lines to
its pane's `feed` stream and reads the pane's `events` stream.
"""

import json
import os
import math
import random
import subprocess
import sys
import threading
import time

TICK = 0.5          # seconds between price moves
BLOTTER = 200       # trades kept in the blotter
CANDLE_TICKS = 10   # price moves to a candle
CANDLES = 150       # candles of history a chart begins with
LADDER_LEVELS = 15  # levels each side of the ladder

# symbol: (name, price, yearly volatility, lot)
EQUITIES = {
    "AAPL": ("Apple", 190.5, 0.25), "MSFT": ("Microsoft", 410.0, 0.22),
    "NVDA": ("Nvidia", 120.3, 0.55), "AMZN": ("Amazon", 180.2, 0.30),
    "GOOG": ("Alphabet", 165.8, 0.28), "META": ("Meta", 500.1, 0.35),
    "TSLA": ("Tesla", 240.6, 0.60), "NFLX": ("Netflix", 610.0, 0.38),
    "ORCL": ("Oracle", 140.2, 0.27), "IBM": ("IBM", 185.4, 0.20),
    "JPM": ("JPMorgan", 198.3, 0.22), "XOM": ("Exxon", 112.7, 0.26),
}
CRYPTO = {
    "BTC-USD": ("Bitcoin", 67_250.0, 0.65), "ETH-USD": ("Ether", 3_480.0, 0.75),
    "SOL-USD": ("Solana", 152.4, 1.0), "XRP-USD": ("XRP", 0.52, 0.9),
    "ADA-USD": ("Cardano", 0.45, 0.95), "DOGE-USD": ("Dogecoin", 0.16, 1.1),
}
# symbol: (sector, shares out in billions, earnings a share, dividend a
# share): made up, as the prices are.
FUNDAMENTALS = {
    "AAPL": ("Technology", 15.3, 6.4, 0.96), "MSFT": ("Technology", 7.4, 11.8, 3.0),
    "NVDA": ("Semiconductors", 24.5, 2.1, 0.04), "AMZN": ("Retail", 10.4, 4.2, 0.0),
    "GOOG": ("Communication", 12.3, 7.5, 0.8), "META": ("Communication", 2.5, 19.6, 2.0),
    "TSLA": ("Automotive", 3.2, 3.1, 0.0), "NFLX": ("Communication", 0.43, 17.7, 0.0),
    "ORCL": ("Technology", 2.8, 4.3, 1.6), "IBM": ("Technology", 0.92, 9.1, 6.68),
    "JPM": ("Financials", 2.9, 16.2, 4.6), "XOM": ("Energy", 4.4, 8.9, 3.8),
}
HEADLINES = [
    "{name} beats estimates on stronger margins", "{name} guides next quarter above consensus",
    "Analyst lifts {symbol} target, keeps buy", "{name} announces a share buyback",
    "{symbol} options volume jumps ahead of earnings", "{name} names a new finance chief",
    "Regulators open a review of {name}", "{name} misses on revenue, shares slip",
    "{symbol} added to a major index", "{name} raises its dividend",
]
NEWS_KEPT = 60      # headlines kept in the news table

FX = {
    "EUR/USD": ("Euro", 1.0850, 0.08), "GBP/USD": ("Sterling", 1.2710, 0.09),
    "USD/JPY": ("Yen", 156.20, 0.10), "USD/CHF": ("Franc", 0.9010, 0.08),
    "AUD/USD": ("Aussie", 0.6640, 0.11), "USD/CAD": ("Loonie", 1.3680, 0.07),
}


class Instrument:
    """One price, walking: geometric Brownian motion, a tick at a time."""

    def __init__(self, symbol, name, price, volatility, kind):
        self.symbol, self.name, self.kind = symbol, name, kind
        self.price = self.open = self.high = self.low = price
        self.volatility = volatility
        self.volume = 0
        self.decimals = 4 if kind == "fx" else (4 if price < 5 else 2)
        # How its row is highlighted (the table's colour code): watched by
        # a price alert (info), the alert just hit (alert, for a while).
        self.watched = False
        self.hit_until = 0.0

    def sigma(self):
        """A move's spread, as a share of the price."""
        seconds_a_year = 252 * 6.5 * 3600 if self.kind == "equity" else 365 * 24 * 3600
        # Sped up a thousandfold: a demo's minutes are a day's moves.
        return self.volatility * math.sqrt(TICK * 1000 / seconds_a_year)

    def step(self):
        self.price *= math.exp(random.gauss(0, self.sigma()))
        self.high, self.low = max(self.high, self.price), min(self.low, self.price)
        self.volume += random.randint(100, 5_000)

    def spread(self):
        tick = 10 ** -self.decimals
        return max(tick, self.price * (0.0001 if self.kind != "crypto" else 0.0005))

    def row(self):
        half = self.spread() / 2
        d = self.decimals
        return {
            "key": self.symbol, "symbol": self.symbol, "name": self.name,
            "bid": round(self.price - half, d), "ask": round(self.price + half, d),
            "last": round(self.price, d),
            "change": round((self.price / self.open - 1) * 100, 2),
            "high": round(self.high, d), "low": round(self.low, d),
            "volume": self.volume,
            "context": context(self),
            "highlight": self.highlight(),
        }

    def highlight(self):
        """Its row's tone: an alert hit, watched, a big move, or none."""
        if time.time() < self.hit_until:
            return "alert"
        if self.watched:
            return "info"
        if abs(self.price / self.open - 1) > 0.03:
            return "warn"
        return None


def ticker(instrument):
    """Its ticker, one of its own: a currency pair's without the slash
    (USDCAD), as a pair's base currency is shared (USD/JPY, USD/CAD)."""
    return instrument.symbol.replace("/", "")


def context(instrument):
    """The FDC3 context of an instrument, sent with a row: every one an
    fdc3.instrument by its own ticker, so a row picked matches its own
    instrument's rows alone."""
    name = instrument.symbol if instrument.kind == "fx" else instrument.name
    return {"type": "fdc3.instrument", "name": name, "id": {"ticker": ticker(instrument)}}


QUOTE_COLUMNS = [
    {"key": "symbol", "name": "Symbol"},
    {"key": "name", "name": "Name"},
    {"key": "bid", "name": "Bid", "type": "number", "trend": True, "tone": "bid"},
    {"key": "ask", "name": "Ask", "type": "number", "trend": True, "tone": "ask"},
    {"key": "last", "name": "Last", "type": "number", "trend": True},
    {"key": "change", "name": "Chg %", "type": "number", "sign": True},
    {"key": "high", "name": "High", "type": "number"},
    {"key": "low", "name": "Low", "type": "number"},
    {"key": "volume", "name": "Volume", "type": "number"},
]

ORDER_FIELDS = [
    {"name": "qty", "label": "Quantity", "type": "number", "min": 1, "max": 10000,
     "required": True, "message": "a quantity from 1 to 10000", "default": "100"},
    {"name": "type", "label": "Order", "type": "choice", "options": ["Market", "Limit"],
     "default": "Market"},
    {"name": "limit", "label": "Limit price", "type": "number", "min": 0},
    {"name": "note", "label": "Note", "type": "text"},
]

TRADING_ACTIONS = [
    {"key": "b", "name": "Buy", "intent": "fdc3.Trade", "fields": ORDER_FIELDS},
    {"key": "s", "name": "Sell", "intent": "fdc3.Trade", "fields": ORDER_FIELDS},
    {"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"},
    {"key": "n", "name": "News", "intent": "fdc3.ViewNews"},
    {"key": "p", "name": "Price alert", "fields": [
        {"name": "above", "label": "Above", "type": "number", "min": 0},
        {"name": "below", "label": "Below", "type": "number", "min": 0},
    ]},
]


# The panes that are not tables, by name: their kind of pane.
PANE_KINDS = {"chart": "candles", "ladder": "ladder"}


class Table:
    """One table pane: its feed written to, its events read."""

    def __init__(self, market, name, pane, kind="table"):
        self.market, self.name = market, name
        if pane is None:
            # With no room beside the focused pane (a terminal and a table
            # want 40 columns each), it opens as a tab there.
            opened = subprocess.run(
                ["imux", "call", "pane.open",
                 json.dumps({"kind": kind, "name": name, "room": "tabs"})],
                capture_output=True, text=True)
            if opened.returncode != 0:
                sys.exit(f"market: no {name} pane: {opened.stderr.strip()}")
            pane = json.loads(opened.stdout)["pane"]
        self.pane = str(pane)
        self.feed = subprocess.Popen(["imux", "stream", "--send", "-p", self.pane, "feed"],
                                     stdin=subprocess.PIPE, text=True)
        self.lock = threading.Lock()

    def send(self, message):
        with self.lock:
            try:
                self.feed.stdin.write(json.dumps(message) + "\n")
                self.feed.stdin.flush()
            except (BrokenPipeError, ValueError):
                self.market.stop.set()

    def listen(self):
        events = subprocess.Popen(["imux", "stream", "-p", self.pane, "events"],
                                  stdout=subprocess.PIPE, text=True)
        for line in events.stdout:
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if self.name == "ladder" and event.get("event") in ("order", "cancel"):
                self.market.heard_ladder(event)
            elif event.get("event") in ("pick", "action"):
                self.market.heard(self, event)
            elif event.get("event") == "fdc3":
                self.market.heard_fdc3(self, event)
        self.market.stop.set()


class Market:
    def __init__(self):
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.instruments = {}
        for kind, book in (("equity", EQUITIES), ("crypto", CRYPTO), ("fx", FX)):
            for symbol, (name, price, volatility) in book.items():
                self.instruments[symbol] = Instrument(symbol, name, price, volatility, kind)
        # By the ticker its FDC3 context names it.
        self.by_ticker = {ticker(i): i for i in self.instruments.values()}
        self.tables = {}
        self.positions = {"AAPL": [300, 182.10], "MSFT": [120, 395.40], "NVDA": [500, 101.75],
                         "BTC-USD": [0.5, 61_200.0], "EUR/USD": [100_000, 1.0790]}
        self.trades = []
        self.trade_number = 0
        self.news = []
        self.news_number = 0
        self.alerts = {}  # symbol: (above, below)
        self.book_symbol = "AAPL"
        # The chart's candles, the newest last, and the ladder's orders.
        self.candles = []
        self.orders = []
        # Whether the tables are on an FDC3 channel (join_channel).
        self.linked = False

    # -------------------------------------------------------------- schemas

    def schema(self, name):
        if name in ("quotes", "crypto", "fx"):
            title = {"quotes": "Equities", "crypto": "Crypto", "fx": "FX"}[name]
            return {"title": title, "columns": QUOTE_COLUMNS, "actions": TRADING_ACTIONS}
        if name == "book":
            return {"title": f"Order book · {self.book_symbol}", "columns": [
                {"key": "bids", "name": "Bid size", "type": "number", "tone": "bid"},
                {"key": "bid", "name": "Bid", "type": "number", "tone": "bid"},
                {"key": "ask", "name": "Ask", "type": "number", "tone": "ask"},
                {"key": "asks", "name": "Ask size", "type": "number", "tone": "ask"},
                {"key": "level", "name": "Level", "type": "number"},
            ]}
        if name == "trades":
            return {"title": "Trades", "columns": [
                {"key": "id", "name": "#", "type": "number"},
                {"key": "time", "name": "Time"},
                {"key": "side", "name": "Side"},
                {"key": "symbol", "name": "Symbol"},
                {"key": "qty", "name": "Qty", "type": "number"},
                {"key": "price", "name": "Price", "type": "number"},
                {"key": "value", "name": "Value", "type": "number"},
                {"key": "mine", "name": "Mine", "type": "bool"},
            ], "actions": [
                {"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"},
            ]}
        if name == "fundamentals":
            return {"title": "Fundamentals", "columns": [
                {"key": "symbol", "name": "Symbol"},
                {"key": "sector", "name": "Sector"},
                {"key": "cap", "name": "Mkt cap $B", "type": "number"},
                {"key": "pe", "name": "P/E", "type": "number"},
                {"key": "yield", "name": "Yield %", "type": "number"},
                {"key": "last", "name": "Last", "type": "number", "trend": True},
            ], "actions": [
                {"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"},
            ]}
        if name == "news":
            return {"title": "News", "columns": [
                {"key": "time", "name": "Time"},
                {"key": "symbol", "name": "Symbol"},
                {"key": "headline", "name": "Headline"},
            ], "actions": [
                {"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"},
            ]}
        return {"title": "Positions", "columns": [
            {"key": "symbol", "name": "Symbol"},
            {"key": "qty", "name": "Qty", "type": "number", "sign": True},
            {"key": "cost", "name": "Avg cost", "type": "number"},
            {"key": "last", "name": "Last", "type": "number", "trend": True},
            {"key": "value", "name": "Value", "type": "number"},
            {"key": "pnl", "name": "P&L", "type": "number", "sign": True},
            {"key": "pnl_pct", "name": "P&L %", "type": "number", "sign": True},
        ], "actions": [
            {"key": "c", "name": "Close", "intent": "fdc3.Trade"},
            {"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"},
        ]}

    # ----------------------------------------------------------------- rows

    def quote_rows(self, kind):
        return [i.row() for i in self.instruments.values() if i.kind == kind]

    def book_rows(self):
        instrument = self.instruments[self.book_symbol]
        tick = instrument.spread()
        rows = []
        for level in range(1, 13):
            rows.append({
                "key": str(level), "level": level,
                "bid": round(instrument.price - tick * (level - 0.5), instrument.decimals),
                "ask": round(instrument.price + tick * (level - 0.5), instrument.decimals),
                "bids": random.randint(1, 40) * 100 * level, "asks": random.randint(1, 40) * 100 * level,
                "context": context(instrument),
                # The inside market (the best bid and ask) stands out.
                "highlight": "info" if level == 1 else None,
            })
        return rows

    def history(self, instrument):
        """Candles of history ending at the instrument's price: a walk
        back from it, each candle CANDLE_TICKS moves."""
        sigma = instrument.sigma()
        closes = [instrument.price]
        for _ in range(CANDLES):
            closes.append(closes[-1] / math.exp(random.gauss(0, sigma * math.sqrt(CANDLE_TICKS))))
        closes.reverse()
        now = time.time()
        candles = []
        for n in range(1, len(closes)):
            o, c = closes[n - 1], closes[n]
            reach = abs(random.gauss(0, sigma * 2))
            candles.append(self.candle(instrument, now - (len(closes) - n) * CANDLE_TICKS * TICK,
                                       o, max(o, c) * (1 + reach), min(o, c) * (1 - reach), c,
                                       random.randint(20, 200) * 1_000))
        return candles

    def candle(self, instrument, at, o, h, l, c, volume):
        d = instrument.decimals
        return {"time": time.strftime("%H:%M:%S", time.localtime(at)), "open": round(o, d),
                "high": round(h, d), "low": round(l, d), "close": round(c, d), "volume": volume}

    def chart_message(self, instrument):
        return {"clear": True, "title": f"{instrument.symbol} · {CANDLE_TICKS * TICK:g}s",
                "decimals": instrument.decimals, "candles": self.candles,
                "last": round(instrument.price, instrument.decimals)}

    def move_candle(self, instrument, moves):
        """The newest candle moved to the price; a new one each CANDLE_TICKS."""
        price = round(instrument.price, instrument.decimals)
        if moves % CANDLE_TICKS == 0 or not self.candles:
            self.candles.append(self.candle(instrument, time.time(), price, price, price, price, 0))
            self.candles = self.candles[-CANDLES * 4:]
        newest = self.candles[-1]
        newest["close"] = price
        newest["high"], newest["low"] = max(newest["high"], price), min(newest["low"], price)
        newest["volume"] += random.randint(1, 20) * 1_000
        return {"candle": newest, "last": price}

    @staticmethod
    def ladder_tick(instrument):
        """A round price step (1, 2 or 5 of a power of ten) at least the
        instrument's spread, and a third of a move: a move goes a few
        rows, so an order away from the market works a while."""
        spread = max(instrument.spread(), instrument.price * instrument.sigma() / 3)
        power = 10 ** math.floor(math.log10(spread))
        for step in (1, 2, 5, 10):
            if step * power >= spread * 0.999:
                return round(step * power, 10)
        return spread

    def ladder_inside(self, instrument):
        tick = self.ladder_tick(instrument)
        bid = math.floor(instrument.price / tick) * tick
        return tick, bid, bid + tick

    def ladder_message(self, instrument):
        """The book for the ladder: sizes deeper as they go, your orders."""
        tick, bid, ask = self.ladder_inside(instrument)
        d = max(instrument.decimals, len(f"{tick:g}".partition(".")[2]))
        lot = 1 if instrument.kind == "crypto" else (10_000 if instrument.kind == "fx" else 100)
        side = lambda best, sign: [[round(best + sign * n * tick, d),
                                    random.randint(1, 10 + n * 4) * lot] for n in range(LADDER_LEVELS)]
        return {"title": f"Ladder · {instrument.symbol}", "tick": tick, "decimals": d,
                "bids": side(bid, -1), "asks": side(ask, 1),
                "last": round(instrument.price, d), "last_size": random.randint(1, 20) * lot,
                "orders": self.orders}

    def heard_ladder(self, event):
        """b or s on the ladder: an order at its price, working until the
        market reaches it; x: your orders at the price cancelled."""
        with self.lock:
            instrument = self.instruments[self.book_symbol]
            price = event.get("price")
            if event.get("event") == "order":
                lot = 1 if instrument.kind == "crypto" else (10_000 if instrument.kind == "fx" else 100)
                self.orders.append({"side": event.get("side"), "price": price, "qty": lot})
            else:
                self.orders = [o for o in self.orders if abs(o["price"] - price) > 1e-9]
            message = self.ladder_message(instrument)
        self.tables["ladder"].send(message)

    def fill_orders(self, instrument):
        """The ladder's orders the market reached, filled: at the best
        price on the other side."""
        _, bid, ask = self.ladder_inside(instrument)
        working = []
        for order in self.orders:
            if order["side"] == "buy" and order["price"] >= ask:
                self.fill(instrument.symbol, "Buy", order["qty"], round(ask, 10))
            elif order["side"] == "sell" and order["price"] <= bid:
                self.fill(instrument.symbol, "Sell", order["qty"], round(bid, 10))
            else:
                working.append(order)
        filled = len(working) != len(self.orders)
        self.orders = working
        return filled

    def fill(self, symbol, side, qty, price):
        """A fill of yours: the position moved, the blotter told."""
        held = self.positions.get(symbol, [0, price])
        signed = qty if side == "Buy" else -qty
        total = held[0] + signed
        if total == 0:
            self.positions.pop(symbol, None)
        elif (held[0] >= 0) == (signed >= 0):
            self.positions[symbol] = [total, (held[0] * held[1] + signed * price) / total]
        else:
            self.positions[symbol] = [total, held[1] if abs(total) < abs(held[0]) else price]
        self.trade(symbol, side, qty, price, True)

    def position_rows(self):
        rows = []
        for symbol, (qty, cost) in self.positions.items():
            instrument = self.instruments[symbol]
            value = qty * instrument.price
            pnl = (instrument.price - cost) * qty
            losing = (instrument.price / cost - 1) * (1 if qty > 0 else -1) < -0.05
            rows.append({"key": symbol, "symbol": symbol, "qty": qty, "cost": round(cost, instrument.decimals),
                         "last": round(instrument.price, instrument.decimals), "value": round(value, 2),
                         "pnl": round(pnl, 2), "pnl_pct": round((instrument.price / cost - 1) * 100, 2),
                         "context": context(instrument),
                         # A position down past 5% is flagged.
                         "highlight": "warn" if losing else None})
        return rows

    def fundamental_rows(self):
        rows = []
        for symbol, (sector, shares, eps, dividend) in FUNDAMENTALS.items():
            instrument = self.instruments[symbol]
            rows.append({"key": symbol, "symbol": symbol, "sector": sector,
                         "cap": round(instrument.price * shares, 1),
                         "pe": round(instrument.price / eps, 1),
                         "yield": round(dividend / instrument.price * 100, 2),
                         "last": round(instrument.price, instrument.decimals),
                         "context": context(instrument)})
        return rows

    def headline(self):
        """A made-up headline about an equity, for the news table."""
        symbol = random.choice(list(FUNDAMENTALS))
        self.news_number += 1
        row = {"key": str(self.news_number), "time": time.strftime("%H:%M:%S"), "symbol": symbol,
               "headline": random.choice(HEADLINES).format(name=EQUITIES[symbol][0], symbol=symbol),
               "context": context(self.instruments[symbol])}
        self.news.append(row)
        gone = [old["key"] for old in self.news[:-NEWS_KEPT]]
        self.news = self.news[-NEWS_KEPT:]
        if "news" in self.tables:
            self.tables["news"].send({"upsert": [row], "remove": gone})

    def trade(self, symbol, side, qty, price, mine):
        self.trade_number += 1
        row = {"key": str(self.trade_number), "id": self.trade_number,
               "time": time.strftime("%H:%M:%S"), "side": side, "symbol": symbol,
               "qty": qty, "price": price, "value": round(qty * price, 2), "mine": mine,
               "context": context(self.instruments[symbol]),
               # The blotter by side; fills of yours in blue.
               "highlight": "info" if mine else side.lower()}
        self.trades.append(row)
        gone = [old["key"] for old in self.trades[:-BLOTTER]]
        self.trades = self.trades[-BLOTTER:]
        if "trades" in self.tables:
            self.tables["trades"].send({"upsert": [row], "remove": gone})

    # --------------------------------------------------------------- events

    def book_on(self, instrument, why):
        """The order book turned to `instrument`."""
        with self.lock:
            if instrument.symbol != self.book_symbol:
                self.orders = []
            self.book_symbol = instrument.symbol
            self.candles = self.history(instrument)
            chart, ladder = self.chart_message(instrument), self.ladder_message(instrument)
        if "chart" in self.tables:
            self.tables["chart"].send(chart)
        if "ladder" in self.tables:
            self.tables["ladder"].send(ladder)
        if "book" in self.tables:
            self.tables["book"].send({"schema": self.schema("book"), "rows": self.book_rows(),
                                      "status": why})

    def instrument_of(self, context):
        """The instrument an FDC3 context names: by its ticker (USDCAD
        for a currency pair), else its symbol as the context's name."""
        context = context or {}
        return (self.by_ticker.get((context.get("id") or {}).get("ticker") or "")
                or self.instruments.get(context.get("name") or ""))

    def heard_fdc3(self, table, event):
        """What the FDC3 agent told a table: a context on its channel, an
        intent raised to it. The order book follows both."""
        if table.name != "book":
            # How a row's intent went, on the table it was raised from.
            if event.get("kind") == "raised" and event.get("choosing"):
                table.send({"status": "raised: choose its handler"})
            elif event.get("kind") == "raised":
                handler = event.get("handler") or {}
                by = f"pane {handler['pane']}" if "pane" in handler else handler.get("app")
                table.send({"status": f"raised: {by} handles it"})
            elif event.get("kind") == "unraised":
                table.send({"status": f"{event.get('intent')}: {event.get('why')}"})
            return
        instrument = self.instrument_of(event.get("context"))
        if event.get("kind") == "context" and instrument:
            self.book_on(instrument, f"over the channel: {instrument.symbol}")
        elif event.get("kind") == "intent":
            if instrument:
                self.book_on(instrument, f"{event.get('intent')}: {instrument.symbol}")
            result = {"shown": instrument.symbol if instrument else None}
            subprocess.run(["imux", "call", "fdc3.result", json.dumps({"id": event.get("id"), "result": result})],
                           capture_output=True)

    def join_channel(self):
        """Every table on one FDC3 channel (MARKET_CHANNEL, red unless
        set): a row picked in one moves the others to the rows of the same
        instrument, and turns the order book, as any pane on it could. The
        book handles ViewChart. Whether the book follows the channel; if
        not, a pick turns the book itself."""
        channel = os.environ.get("MARKET_CHANNEL", "red")
        joined = True
        for name, table in self.tables.items():
            if name not in PANE_KINDS:
                done = subprocess.run(["imux", "fdc3", "-p", table.pane, "join", channel],
                                      capture_output=True)
                joined = joined and done.returncode == 0
        if "book" not in self.tables or not joined:
            return False
        subprocess.run(["imux", "fdc3", "-p", self.tables["book"].pane, "add", "fdc3.ViewChart",
                        "fdc3.instrument"], capture_output=True)
        return True

    def heard(self, table, event):
        key, kind = event.get("row"), event.get("event")
        instrument = self.instruments.get(key) or self.instruments.get(
            ((event.get("cells") or {}).get("symbol")) or "")
        if kind == "pick" and instrument and table.name in ("quotes", "crypto", "fx"):
            # A quote picked: on a channel, its context turns the book;
            # else the book is turned here.
            if not self.linked:
                self.book_on(instrument, f"order book: {instrument.symbol}")
            table.send({"status": f"picked {instrument.symbol}"})
            return
        if kind != "action" or instrument is None:
            return
        action, values = event.get("action"), event.get("values") or {}
        symbol = instrument.symbol
        if action in ("b", "s", "c"):
            with self.lock:
                held = self.positions.get(symbol, [0, instrument.price])
                if action == "c":
                    qty, side = abs(held[0]), "Sell" if held[0] > 0 else "Buy"
                else:
                    qty, side = values.get("qty") or 100, "Buy" if action == "b" else "Sell"
                    if instrument.kind != "crypto":
                        qty = int(qty)
                limit = values.get("limit")
                price = round(instrument.price + (instrument.spread() / 2 if side == "Buy" else -instrument.spread() / 2),
                              instrument.decimals)
                if values.get("type") == "Limit" and limit and (
                        (side == "Buy" and limit < price) or (side == "Sell" and limit > price)):
                    table.send({"alert": {"level": "info", "row": key,
                                          "text": f"{side} {qty} {symbol} @ {limit} rests: the market is {price}"}})
                    return
                self.fill(symbol, side, qty, price)
            table.send({"alert": {"level": "info", "row": key,
                                  "text": f"filled: {side} {qty} {symbol} @ {price}"}})
            if "positions" in self.tables:
                self.tables["positions"].send({"rows": self.position_rows()})
        elif action == "p":
            with self.lock:
                self.alerts[symbol] = (values.get("above"), values.get("below"))
                instrument.watched = True
            table.send({"alert": {"level": "info", "row": key,
                                  "text": f"watching {symbol}: above {values.get('above')}, below {values.get('below')}"}})
        elif not self.linked:
            intent = event.get("intent")
            table.send({"alert": {"level": "info", "row": key,
                                  "text": f"{event.get('name')} {symbol}: {intent}, which nothing handles"}})

    # ------------------------------------------------------------------ run

    def start(self, wanted):
        for name, pane in wanted:
            self.tables[name] = Table(self, name, pane, PANE_KINDS.get(name, "table"))
        book = self.instruments[self.book_symbol]
        self.candles = self.history(book)
        for name, table in self.tables.items():
            first = {"schema": self.schema(name), "status": "live"}
            if name == "chart":
                first = self.chart_message(book)
            elif name == "ladder":
                first = self.ladder_message(book)
            elif name in ("quotes", "crypto", "fx"):
                first["rows"] = self.quote_rows({"quotes": "equity"}.get(name, name))
            elif name == "book":
                first["rows"] = self.book_rows()
            elif name == "positions":
                first["rows"] = self.position_rows()
            elif name == "fundamentals":
                first["rows"] = self.fundamental_rows()
            table.send(first)
            threading.Thread(target=table.listen, daemon=True).start()
        self.linked = self.join_channel()
        # A trade in every instrument to begin with, so a row picked
        # anywhere has its trades to go to, then the street's.
        for instrument in random.sample(list(self.instruments.values()), len(self.instruments)):
            self.street_trade(instrument)
        for _ in range(6):
            self.street_trade()
        # A story about every equity to begin with, newest last.
        for _ in range(24):
            self.headline()

    def street_trade(self, instrument=None):
        """Someone else's trade, for the blotter: in `instrument`, else any."""
        instrument = instrument or random.choice(list(self.instruments.values()))
        lot = 1 if instrument.kind == "crypto" else (10_000 if instrument.kind == "fx" else 100)
        self.trade(instrument.symbol, random.choice(["Buy", "Sell"]), random.randint(1, 50) * lot,
                   round(instrument.price, instrument.decimals), False)

    def run(self):
        moves = 0
        while not self.stop.wait(TICK):
            moves += 1
            with self.lock:
                moved = random.sample(list(self.instruments.values()), 6)
                for instrument in moved:
                    instrument.step()
                warnings = []
                for instrument in moved:
                    above, below = self.alerts.get(instrument.symbol, (None, None))
                    if (above and instrument.price > above) or (below and instrument.price < below):
                        warnings.append(instrument)
                        self.alerts.pop(instrument.symbol, None)
                        instrument.watched = False
                        instrument.hit_until = time.time() + 5
            for name, kind in (("quotes", "equity"), ("crypto", "crypto"), ("fx", "fx")):
                if name not in self.tables:
                    continue
                rows = [i.row() for i in moved if i.kind == kind]
                message = {"upsert": rows} if rows else {}
                for instrument in warnings:
                    if instrument.kind == kind:
                        message["alert"] = {"level": "warn", "row": instrument.symbol,
                                            "text": f"{instrument.symbol} crossed your alert at {instrument.row()['last']}"}
                for instrument in moved:
                    if instrument.kind == kind and abs(instrument.price / instrument.open - 1) > 0.04:
                        message["alert"] = {"level": "warn", "row": instrument.symbol,
                                            "text": f"{instrument.symbol} {instrument.row()['change']:+}% on the day"}
                        instrument.open = instrument.price
                if message:
                    self.tables[name].send(message)
            if "book" in self.tables:
                self.tables["book"].send({"rows": self.book_rows()})
            with self.lock:
                book = self.instruments[self.book_symbol]
                if book not in moved:
                    book.step()
                candle = self.move_candle(book, moves)
                filled = self.fill_orders(book)
                ladder = self.ladder_message(book)
            if "chart" in self.tables:
                self.tables["chart"].send(candle)
            if "ladder" in self.tables:
                self.tables["ladder"].send(ladder)
            if filled and "positions" in self.tables:
                self.tables["positions"].send({"rows": self.position_rows()})
            if "positions" in self.tables and moves % 2 == 0:
                self.tables["positions"].send({"rows": self.position_rows()})
            if random.random() < 0.6:
                self.street_trade()
            if "fundamentals" in self.tables and moves % 4 == 0:
                self.tables["fundamentals"].send({"upsert": self.fundamental_rows()})
            if random.random() < 0.08:
                self.headline()


def main():
    names = ["quotes", "crypto", "fx", "book", "trades", "positions", "fundamentals", "news",
             "chart", "ladder"]
    wanted = []
    for word in sys.argv[1:] or names:
        name, _, pane = word.partition("=")
        if name not in names:
            sys.exit(f"market: no table {name}: {', '.join(names)}")
        wanted.append((name, int(pane) if pane else None))
    market = Market()
    market.start(wanted)
    try:
        market.run()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
