(deftemplate tt (slot v))
(defrule r (test (do-for-fact ((?f tt)) TRUE (bind ?f 1))) =>)
