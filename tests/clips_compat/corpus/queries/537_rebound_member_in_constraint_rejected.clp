(deftemplate tt (slot v))
(defrule r
  (tt (v ?x&:(do-for-all-facts ((?f tt)) TRUE (do-for-fact ((?g tt)) TRUE (if (eq ?g ?f) then (bind ?f 1))))))
  =>)
