; A loop or query evaluates all of its values and its first condition, also if one of
; them has led to an error in a condition.
(deftemplate part (slot id))
(deffacts parts (part (id 1)) (part (id 2)))
(defrule positive (item ?x&:(> ?x 0)) =>)
(defrule count (go count) => (loop-for-count (?i (nth$ 1 (create$ 1 (assert (item a1)))) (nth$ 1 (create$ 2 (assert (item b1))))) (assert (never))) (assert (never)))
(defrule all (go all) => (do-for-all-facts ((?f (nth$ 1 (create$ part (assert (item a2)))))) (assert (all ?f:id)) (assert (never))) (assert (never)))
(defrule delayed (go delayed) => (delayed-do-for-all-facts ((?f (nth$ 1 (create$ part (assert (item a3)))))) (assert (delayed ?f:id)) (assert (never))) (assert (never)))
(defrule one (go one) => (do-for-fact ((?f (nth$ 1 (create$ part (assert (item a4))))) (?g (nth$ 1 (create$ part (assert (item b4)))))) (assert (one ?f:id ?g:id)) (assert (never))) (assert (never)))
(defrule expanded (go expanded) => (do-for-all-facts ((?f (expand$ (create$ part (nth$ 1 (create$ part (assert (item a5)))))))) (assert (expanded ?f:id)) (assert (never))) (assert (never)))
(defrule none (go none) => (do-for-all-facts ((?f (nth$ 1 (create$ go (assert (item a6)))))) (and FALSE (assert (never))) (assert (never))) (assert (never)))
