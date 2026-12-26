; Saved from an ASCII-mode engine, which stores its symbols and strings as ASCII.
(deffacts fixture-text-seed (fixture-text "saved \"text\"" saved-symbol))
(defrule fixture-text-join
  (fixture-text ?text ?symbol) (fixture-text-go ?text ?symbol)
  => (printout t "text " ?text " " ?symbol crlf))
