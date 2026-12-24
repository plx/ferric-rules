; Every new activation takes one draw from the stream that random reads.
(deftemplate item (slot n))
(defrule start
  =>
  (seed 42)
  (assert (item (n 1)) (item (n 2)))
  (printout t "after asserts " (random) crlf)
  (assert (unmatched))
  (printout t "no activation " (random) crlf))
(defrule take
  (item (n ?n))
  =>
  (printout t "item " ?n " " (random 1 1000) crlf))
