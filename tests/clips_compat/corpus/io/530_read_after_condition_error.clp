; What `read` and `readline` give after an error in a condition has halted the engine.
(defrule positive (item ?x&:(> ?x 0)) =>)
(deffunction bad (?x) (assert (item ?x)) TRUE)
(defrule reads => (format t "%s, %s, %s%n" (bad a) (read) (readline)))
