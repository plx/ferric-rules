(deffacts startup
    (count 0))

(defrule advance
    ?current <- (count ?n&:(< ?n 100000))
    =>
    (retract ?current)
    (assert (count (+ ?n 1))))
