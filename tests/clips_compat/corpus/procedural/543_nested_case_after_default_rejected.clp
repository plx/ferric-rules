(defrule r
  =>
  (switch 1 (case 1 then (switch 2 (default x) (case 2 then))) (default 5)))
