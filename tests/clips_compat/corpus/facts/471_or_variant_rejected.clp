(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (cardinality 0 2)))
(defrule r (or ?f <- (other) ?f <- (item (n 1))) => (modify ?f (n 99)))
