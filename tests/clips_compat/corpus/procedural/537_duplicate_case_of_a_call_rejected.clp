; The names of the variables that the expressions bind do not matter.
(deffunction f (?x)
  (switch ?x
    (case (progn$ (?a (create$ 1 2)) (+ ?a ?a-index)) then first)
    (case (progn$ (?b (create$ 1 2)) (+ ?b ?b-index)) then second)))
